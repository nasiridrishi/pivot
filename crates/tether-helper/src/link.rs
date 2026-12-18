//! Everything one `Create` makes, and its removal.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use andeth_proto::{Counters, Routing};

use crate::bpf::Bpf;
use crate::feth::{self, Feth};
use crate::log;
use crate::rank::{self, Rank};
use crate::record::{self, Entry, Record};
use crate::relay::Relay;

const IPCONFIG: &str = "/usr/sbin/ipconfig";
/// Locally administered, and recognisable as andeth's in `ifconfig`.
const HIDDEN_MAC_PREFIX: [u8; 4] = [0x02, b'A', b'N', b'D'];
static SOCKET_BUFFER: libc::c_int = 1024 * 1024;

/// How long the DHCP client may take to notice a new interface.
const DHCP_PATIENCE: Duration = Duration::from_secs(8);
const DHCP_RETRY: Duration = Duration::from_millis(200);
/// How long a service that is going to run takes to appear, with margin.
const DHCP_SETTLE: Duration = Duration::from_secs(1);

pub enum CreateError {
    System(io::Error),
    Dhcp(io::Error),
}

impl From<io::Error> for CreateError {
    fn from(e: io::Error) -> Self {
        Self::System(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dhcp {
    /// Leave address configuration entirely to the system.
    None,
    /// Ask the system's DHCP client to run on the interface.
    Ipconfig,
}

/// Fields drop in order: the rank goes first, so that traffic has somewhere else to go, and
/// the relay stops before the interfaces it uses are destroyed.
pub struct Link {
    rank: Rank,
    relay: Relay,
    hidden: Feth,
    visible: Feth,
    _record: SavedRecord,
    dhcp: Dhcp,
}

/// Removes the record when the interfaces it lists are gone.
struct SavedRecord;

impl SavedRecord {
    fn save(record: &Record) -> io::Result<Self> {
        record.save(Path::new(record::PATH))?;
        Ok(Self)
    }
}

impl Drop for SavedRecord {
    fn drop(&mut self) {
        if let Err(e) = Record::remove(Path::new(record::PATH)) {
            log!("could not remove the state record", error = e);
        }
    }
}

impl Link {
    pub fn create(mac: [u8; 6], mtu: u16, dhcp: Dhcp) -> Result<(Self, OwnedFd), CreateError> {
        let mut hidden_mac = [0; 6];
        hidden_mac[..4].copy_from_slice(&HIDDEN_MAC_PREFIX);
        hidden_mac[4..].copy_from_slice(&mac[4..]);
        // Declared before the interfaces, so that it outlives them if a later step fails.
        let saved = SavedRecord::save(&Record::default())?;
        let entry = |feth: &Feth, mac| {
            Some(Entry {
                name: feth.name.clone(),
                mac,
            })
        };
        let visible = Feth::create()?;
        let mut record = Record {
            visible: entry(&visible, mac),
            hidden: None,
        };
        record.save(Path::new(record::PATH))?;
        visible.set_mac(mac)?;
        let hidden = Feth::create()?;
        record.hidden = entry(&hidden, hidden_mac);
        record.save(Path::new(record::PATH))?;
        hidden.set_mac(hidden_mac)?;
        visible.set_mtu(mtu)?;
        hidden.set_mtu(mtu)?;
        visible.set_peer(&hidden)?;
        let bpf = Bpf::attach(&hidden.name)?;
        hidden.set_up(true)?;
        visible.set_up(true)?;

        let (ours, theirs) = UnixStream::pair()?;
        for s in [&ours, &theirs] {
            set_buffers(s)?;
        }
        let relay = Relay::start(bpf, ours)?;
        let link = Self {
            rank: Rank::new(&visible.name),
            relay,
            hidden,
            visible,
            _record: saved,
            dhcp,
        };
        if dhcp == Dhcp::Ipconfig {
            let started = Instant::now();
            retry(DHCP_PATIENCE, DHCP_RETRY, || {
                request_dhcp(&link.visible.name)
            })
            .map_err(CreateError::Dhcp)?;
            log!(
                "dhcp requested",
                after = format_args!("{:?}", started.elapsed())
            );
        }
        log!(
            "link up",
            visible = link.visible.name,
            hidden = link.hidden.name
        );
        Ok((link, theirs.into()))
    }

    pub fn interface(&self) -> &str {
        &self.visible.name
    }

    pub fn counters(&self) -> Counters {
        self.relay.counters()
    }

    pub fn set_up(&self, up: bool) -> io::Result<()> {
        self.visible.set_up(up)
    }

    pub fn set_routing(&mut self, routing: Routing) -> io::Result<()> {
        self.rank.set(routing)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if self.dhcp == Dhcp::Ipconfig
            && let Err(e) = ipconfig(&self.visible.name, "NONE")
        {
            log!(
                "could not stop DHCP",
                interface = self.visible.name,
                error = e
            );
        }
    }
}

/// Removes whatever an earlier helper left behind. The caller makes sure none is running.
pub fn sweep() -> io::Result<()> {
    let path = Path::new(record::PATH);
    let Some(record) = Record::load(path)? else {
        return Ok(());
    };
    for name in record::owned(&record, feth::observe) {
        log!("removing leftover", interface = name);
        if let Err(e) = rank::release_leftover(&name) {
            log!("could not look for a rank", interface = name, error = e);
        }
        if let Err(e) = ipconfig(&name, "NONE") {
            log!("could not stop DHCP", interface = name, error = e);
        }
        feth::destroy(&name)?;
    }
    Record::remove(path)
}

/// Right after an interface is created, the client may refuse it, or report success and yet
/// run no service on it.
fn request_dhcp(interface: &str) -> io::Result<()> {
    ipconfig(interface, "DHCP")?;
    thread::sleep(DHCP_SETTLE);
    if has_ipv4_service(interface)? {
        Ok(())
    } else {
        log!("dhcp request was dropped", interface = interface);
        Err(io::Error::other("the DHCP request did not stay"))
    }
}

fn has_ipv4_service(interface: &str) -> io::Result<bool> {
    let output = Command::new(IPCONFIG)
        .args(["getsummary", interface])
        .env_clear()
        .stdin(Stdio::null())
        .output()?;
    Ok(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("IPv4"))
}

/// The client answers "interface doesn't exist" for a moment after an interface is created.
fn retry<T>(
    patience: Duration,
    pause: Duration,
    mut attempt: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let deadline = Instant::now() + patience;
    loop {
        match attempt() {
            Err(_) if Instant::now() + pause < deadline => thread::sleep(pause),
            result => return result,
        }
    }
}

/// `interface` is always a name the kernel gave to `Feth::create`.
fn ipconfig(interface: &str, method: &'static str) -> io::Result<()> {
    let status = Command::new(IPCONFIG)
        .args(["set", interface, method])
        .env_clear()
        .stdin(Stdio::null())
        .status()?;
    log!(
        "ipconfig",
        interface = interface,
        method = method,
        status = status
    );
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("ipconfig set {method}: {status}")))
    }
}

fn set_buffers(s: &UnixStream) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    for option in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
        // SAFETY: the option value is a live c_int of the stated size.
        let r = unsafe {
            libc::setsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&raw const SOCKET_BUFFER).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAUSE: Duration = Duration::from_millis(1);

    #[test]
    fn retry_stops_at_the_first_success() {
        let mut calls = 0;
        let result = retry(Duration::from_secs(5), PAUSE, || {
            calls += 1;
            if calls < 4 {
                Err(io::Error::other("not yet"))
            } else {
                Ok(calls)
            }
        });
        assert_eq!(result.unwrap(), 4);
    }

    #[test]
    fn retry_gives_up_with_the_last_error() {
        let mut calls = 0;
        let result: io::Result<()> = retry(Duration::from_millis(20), PAUSE, || {
            calls += 1;
            Err(io::Error::other("never"))
        });
        assert_eq!(result.unwrap_err().to_string(), "never");
        assert!(calls > 1);
    }
}
