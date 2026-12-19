//! Accepts one client at a time and carries out its requests.

use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt, chown};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use andeth_proto::{Counters, Outcome, REQUEST_LEN, Reply, Request, Routing, SOCKET_PATH, fd};

use crate::guardian::{self, Role};
use crate::link::{self, CreateError, Dhcp, Link};
use crate::log;
use crate::rank::{self, Rank};

static STOP: AtomicBool = AtomicBool::new(false);
const TICK_MS: libc::c_int = 250;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, SeqCst);
}

/// Runs the server in a child process, and cleans up after it if it dies.
pub fn guarded(uid: u32, dhcp: Dhcp) -> io::Result<()> {
    match guardian::split()? {
        Role::Worker(pipe) => run(uid, dhcp, &pipe),
        Role::Guardian { worker, _alive } => {
            if guardian::watch(worker)? {
                return Ok(());
            }
            link::sweep()?;
            rank::release_orphans();
            let path = Path::new(SOCKET_PATH);
            if no_server(path) {
                remove_socket(path);
            }
            Err(io::Error::other("the worker died"))
        }
    }
}

/// Removes leftovers, unless a helper is running.
pub fn cleanup() -> io::Result<()> {
    if running() {
        return Err(io::Error::other("tether-helper is running"));
    }
    link::sweep()?;
    rank::release_orphans();
    remove_socket(Path::new(SOCKET_PATH));
    Ok(())
}

pub fn running() -> bool {
    !no_server(Path::new(SOCKET_PATH))
}

fn no_server(path: &Path) -> bool {
    UnixStream::connect(path).is_err()
}

fn remove_socket(path: &Path) {
    // Either may already be gone, and the directory stays if anything else is in it.
    let _ = fs::remove_file(path);
    if let Some(dir) = path.parent() {
        let _ = fs::remove_dir(dir);
    }
}

fn run(uid: u32, dhcp: Dhcp, guardian: &OwnedFd) -> io::Result<()> {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic.
        unsafe { libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as usize) };
    }
    let path = Path::new(SOCKET_PATH);
    let listener = bind(path, uid)?;
    link::sweep()?;
    rank::release_orphans();
    log!("listening", path = SOCKET_PATH, uid = uid);
    let result = accept_loop(&listener, uid, dhcp, guardian);
    remove_socket(path);
    result
}

fn bind(path: &Path, uid: u32) -> io::Result<UnixListener> {
    let dir = path.parent().expect("the socket path has a parent");
    match fs::DirBuilder::new().mode(0o755).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(io::Error::other(
            "socket directory is not a private root directory",
        ));
    }
    if let Ok(old) = fs::symlink_metadata(path) {
        if !old.file_type().is_socket() {
            return Err(io::Error::other("socket path is occupied by another file"));
        }
        if !no_server(path) {
            return Err(io::Error::other("another tether-helper is running"));
        }
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    chown(path, Some(uid), None)?;
    Ok(listener)
}

fn accept_loop(
    listener: &UnixListener,
    uid: u32,
    dhcp: Dhcp,
    guardian: &OwnedFd,
) -> io::Result<()> {
    while !stopping(guardian) {
        if !readable(listener.as_raw_fd())? {
            continue;
        }
        let (client, _) = listener.accept()?;
        match peer_uid(&client) {
            Ok(peer) if peer == uid => {
                log!("client connected", uid = peer);
                if let Err(e) = serve(&client, dhcp, guardian) {
                    log!("client failed", error = e);
                }
                log!("client gone");
            }
            Ok(peer) => log!("client refused", uid = peer),
            Err(e) => log!("client refused", error = e),
        }
    }
    Ok(())
}

/// What one client has asked for. All of it goes when the client does.
#[derive(Default)]
struct Session {
    link: Option<Link>,
    preferred: Option<Rank>,
}

/// Returns when the client disconnects. Whatever it had is dropped.
fn serve(client: &UnixStream, dhcp: Dhcp, guardian: &OwnedFd) -> io::Result<()> {
    client.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    client.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let mut session = Session::default();
    let mut bytes = [0; REQUEST_LEN];
    while !stopping(guardian) {
        if let Some(link) = &mut session.link {
            link.keep_dhcp();
        }
        if !readable(client.as_raw_fd())? {
            continue;
        }
        match (&mut &*client).read_exact(&mut bytes) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let (outcome, relay) = match Request::decode(&bytes) {
            Ok(request) => handle(&mut session, request, dhcp),
            Err(e) => {
                log!("bad request", reason = format_args!("{e:?}"));
                (Outcome::BadRequest, None)
            }
        };
        let reply = Reply {
            outcome,
            interface: session.link.as_ref().map_or("", Link::interface).to_owned(),
            counters: session
                .link
                .as_ref()
                .map_or(Counters::default(), Link::counters),
        };
        fd::send(client, &reply.encode(), relay.as_ref().map(AsFd::as_fd))?;
    }
    Ok(())
}

fn handle(session: &mut Session, request: Request, dhcp: Dhcp) -> (Outcome, Option<OwnedFd>) {
    let link = &mut session.link;
    match (request, link.as_mut()) {
        (Request::Prefer(unit), _) => {
            // The earlier rank goes first, so that two interfaces are never both first.
            session.preferred = None;
            let Some(unit) = unit else {
                return (Outcome::Done, None);
            };
            match prefer(unit) {
                Ok(rank) => {
                    session.preferred = Some(rank);
                    (Outcome::Done, None)
                }
                Err(e) => {
                    log!("preference not set", unit = unit, error = e);
                    (system(&e), None)
                }
            }
        }
        (Request::Hello | Request::Status, _) => (Outcome::Done, None),
        (Request::Create { .. }, Some(_)) => (Outcome::WrongState, None),
        (Request::Create { mac, mtu }, None) => match Link::create(mac, mtu, dhcp) {
            Ok((new, relay)) => {
                *link = Some(new);
                (Outcome::Done, Some(relay))
            }
            Err(CreateError::System(e)) => {
                log!("create failed", error = e);
                (system(&e), None)
            }
            Err(CreateError::Dhcp(e)) => {
                log!("create failed", error = e);
                (Outcome::Dhcp, None)
            }
        },
        (Request::LinkState { up }, Some(l)) => match l.set_up(up) {
            Ok(()) => (Outcome::Done, None),
            Err(e) => (system(&e), None),
        },
        (Request::Route(routing), Some(l)) => match l.set_routing(routing) {
            Ok(()) => (Outcome::Done, None),
            Err(e) => {
                log!("routing not changed", error = e);
                (system(&e), None)
            }
        },
        (Request::LinkState { .. } | Request::Route(_), None) => (Outcome::WrongState, None),
        (Request::Destroy, _) => {
            *link = None;
            (Outcome::Done, None)
        }
    }
}

fn prefer(unit: u8) -> io::Result<Rank> {
    let mut rank = Rank::new(&rank::built_in(unit)?);
    rank.set(Routing::Always)?;
    Ok(rank)
}

fn stopping(guardian: &OwnedFd) -> bool {
    STOP.load(SeqCst) || guardian::guardian_gone(guardian)
}

fn system(e: &io::Error) -> Outcome {
    Outcome::System(e.raw_os_error().unwrap_or(libc::EIO))
}

fn peer_uid(client: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both out-pointers are live.
    if unsafe { libc::getpeereid(client.as_raw_fd(), &mut uid, &mut gid) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// Waits one tick, so that signals are noticed.
fn readable(fd: libc::c_int) -> io::Result<bool> {
    let mut p = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live pollfd.
    let n = unsafe { libc::poll(&mut p, 1, TICK_MS) };
    if n < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(e)
        };
    }
    Ok(n > 0)
}
