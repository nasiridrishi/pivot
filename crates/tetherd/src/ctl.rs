//! The per-user socket through which the CLI talks to a running supervisor.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::settings::Routing;
use crate::supervisor::{Shared, Status};

const TIMEOUT: Duration = Duration::from_secs(2);
const LONGEST: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Status,
    Connect,
    Disconnect,
    SetRouting(Routing),
    SetAutoConnect(bool),
    SetWatchLinks(bool),
    SetAutoSwitch(bool),
    /// A host name or an IPv4 address, or nothing for what tetherd finds itself.
    SetImportantHost(Option<String>),
    /// An interface name, or nothing to leave the choice to macOS.
    SwitchTo(Option<String>),
}

pub fn default_path() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Application Support/andeth/tetherd.sock"))
}

/// Removes the socket file on drop.
pub struct Server {
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        // It may be gone already, for example after a test.
        let _ = fs::remove_file(&self.path);
    }
}

/// Fails if another supervisor is running.
pub fn serve(
    path: &Path,
    shared: Arc<Shared>,
    on_disconnect: impl Fn() + Send + 'static,
) -> anyhow::Result<Server> {
    let dir = path.parent().context("socket path has no directory")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("could not create {}", dir.display()))?;
    if fs::metadata(dir)?.uid() != uid() {
        bail!("{} belongs to another user", dir.display());
    }
    if request(path, &Request::Status)?.is_some() {
        bail!("tetherd is already running");
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let listener =
        UnixListener::bind(path).with_context(|| format!("could not bind {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    thread::spawn(move || {
        for client in listener.incoming() {
            let result = client
                .map_err(anyhow::Error::from)
                .and_then(|c| answer(&c, &shared, &on_disconnect));
            if let Err(e) = result {
                warn!(error = format!("{e:#}"), "control client failed");
            }
        }
    });
    Ok(Server {
        path: path.to_owned(),
    })
}

fn answer(client: &UnixStream, shared: &Shared, on_disconnect: &impl Fn()) -> anyhow::Result<()> {
    client.set_read_timeout(Some(TIMEOUT))?;
    client.set_write_timeout(Some(TIMEOUT))?;
    if peer(client)? != uid() {
        bail!("client belongs to another user");
    }
    let mut line = String::new();
    BufReader::new(client.take(LONGEST)).read_line(&mut line)?;
    match serde_json::from_str(&line).context("unreadable request")? {
        Request::Status => {}
        Request::Connect => shared.connect(),
        Request::SetRouting(routing) => shared.choose_routing(routing),
        Request::SetAutoConnect(on) => shared.set_auto_connect(on),
        Request::SetWatchLinks(on) => shared.set_watch_links(on),
        Request::SetAutoSwitch(on) => shared.set_auto_switch(on),
        Request::SetImportantHost(host) => shared.set_important_host(host),
        Request::SwitchTo(interface) => shared.switch_to(interface.as_deref()),
        Request::Disconnect => {
            shared.disconnect();
            on_disconnect();
        }
    }
    let mut reply = serde_json::to_string(&shared.status())?;
    reply.push('\n');
    (&mut &*client).write_all(reply.as_bytes())?;
    Ok(())
}

/// `None` if no supervisor is running.
pub fn request(path: &Path, request: &Request) -> anyhow::Result<Option<Status>> {
    let Ok(mut socket) = UnixStream::connect(path) else {
        return Ok(None);
    };
    socket.set_read_timeout(Some(TIMEOUT))?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    let mut line = serde_json::to_string(request)?;
    line.push('\n');
    socket.write_all(line.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(socket.take(LONGEST)).read_line(&mut reply)?;
    serde_json::from_str(&reply)
        .context("unreadable reply from tetherd")
        .map(Some)
}

fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

fn peer(client: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both out-pointers are live.
    if unsafe { libc::getpeereid(client.as_raw_fd(), &mut uid, &mut gid) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::State;

    /// The menu bar app writes these itself.
    #[test]
    fn requests_have_these_forms() {
        for (request, text) in [
            (Request::Status, r#""status""#),
            (Request::Connect, r#""connect""#),
            (Request::Disconnect, r#""disconnect""#),
            (
                Request::SetRouting(Routing::Always),
                r#"{"set_routing":"always"}"#,
            ),
            (
                Request::SetAutoConnect(false),
                r#"{"set_auto_connect":false}"#,
            ),
            (Request::SetWatchLinks(true), r#"{"set_watch_links":true}"#),
            (Request::SetAutoSwitch(true), r#"{"set_auto_switch":true}"#),
            (
                Request::SetImportantHost(Some("example.com".into())),
                r#"{"set_important_host":"example.com"}"#,
            ),
            (
                Request::SetImportantHost(None),
                r#"{"set_important_host":null}"#,
            ),
            (
                Request::SwitchTo(Some("en1".into())),
                r#"{"switch_to":"en1"}"#,
            ),
            (Request::SwitchTo(None), r#"{"switch_to":null}"#),
        ] {
            assert_eq!(serde_json::to_string(&request).unwrap(), text);
        }
    }

    #[test]
    fn one_server_answers_and_a_second_is_refused() {
        let dir = std::env::temp_dir().join(format!("andeth-ctl-{}", std::process::id()));
        let path = dir.join("s");
        assert_eq!(request(&path, &Request::Status).unwrap(), None);
        let shared = Arc::new(Shared::default());
        let server = serve(&path, shared.clone(), || {}).unwrap();
        let status = request(&path, &Request::Status).unwrap().unwrap();
        assert_eq!(status.state, State::Waiting);
        assert!(serve(&path, shared, || {}).is_err());
        let status = request(&path, &Request::SetRouting(Routing::Always)).unwrap();
        assert_eq!(status.unwrap().settings.routing, Routing::Always);
        let status = request(&path, &Request::SetAutoConnect(false)).unwrap();
        assert!(!status.unwrap().settings.auto_connect);
        let mut bad = UnixStream::connect(&path).unwrap();
        bad.write_all(b"nonsense\n").unwrap();
        drop(bad);
        assert!(request(&path, &Request::Disconnect).unwrap().is_some());
        drop(server);
        assert!(!path.exists());
        fs::remove_dir(&dir).unwrap();
    }
}
