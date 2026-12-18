//! Where the link comes when macOS chooses the interface for default traffic.
//!
//! The rank is put on the interface, not on its network service: IPConfiguration removes a
//! service's rank each time it publishes a lease (bootp, `ipconfigd.c`, "remove Rank"). An
//! interface rank belongs to the process that asked for it, and macOS drops it when that
//! process ends (configd, `IPMonitorControlServer.c`). Here that is a `scutil` that does
//! nothing else.

use std::io;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use andeth_proto::Routing;

use crate::log;

const SCUTIL: &str = "/usr/sbin/scutil";
const PATIENCE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);

/// One line of what `scutil` shows for an interface.
#[derive(Debug, PartialEq, Eq)]
struct Assertion {
    process: String,
    pid: libc::pid_t,
    rank: String,
}

pub struct Rank {
    /// Always a name the kernel gave to `Feth::create`, or one `built_in` made.
    interface: String,
    holder: Option<Child>,
}

impl Rank {
    pub fn new(interface: &str) -> Self {
        Self {
            interface: interface.to_owned(),
            holder: None,
        }
    }

    pub fn set(&mut self, routing: Routing) -> io::Result<()> {
        self.clear()?;
        let Some(rank) = primary_rank(routing) else {
            return Ok(());
        };
        let holder = scutil(&self.interface)
            .args(["set", rank])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = holder.id() as libc::pid_t;
        self.holder = Some(holder);
        let held = |all: &[Assertion]| all.iter().any(|a| a.pid == pid && a.rank == rank);
        if !self.wait_until(held)? {
            self.release()?;
            return Err(io::Error::other("macOS did not take the rank"));
        }
        log!("rank set", interface = self.interface, rank = rank);
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        let Some(pid) = self.release()? else {
            return Ok(());
        };
        if self.wait_until(|all| all.iter().all(|a| a.pid != pid))? {
            log!("rank cleared", interface = self.interface);
            Ok(())
        } else {
            Err(io::Error::other("the earlier rank did not go away"))
        }
    }

    /// Returns the process that held a rank, if one did.
    fn release(&mut self) -> io::Result<Option<libc::pid_t>> {
        let Some(mut holder) = self.holder.take() else {
            return Ok(None);
        };
        holder.kill()?;
        holder.wait()?;
        Ok(Some(holder.id() as libc::pid_t))
    }

    fn wait_until(&self, done: impl Fn(&[Assertion]) -> bool) -> io::Result<bool> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if done(&assertions(&self.interface)?) {
                return Ok(true);
            }
            if Instant::now() > deadline {
                return Ok(false);
            }
            thread::sleep(POLL);
        }
    }
}

impl Drop for Rank {
    fn drop(&mut self) {
        if let Err(e) = self.release() {
            log!(
                "could not release the rank",
                interface = self.interface,
                error = e
            );
        }
    }
}

/// The name of a built-in interface, if this Mac has one with that unit.
pub fn built_in(unit: u8) -> io::Result<String> {
    let name = format!("en{unit}");
    let c_name = std::ffi::CString::new(name.as_str()).expect("no NUL in the name");
    // SAFETY: the pointer is a live NUL-terminated string.
    if unsafe { libc::if_nametoindex(c_name.as_ptr()) } == 0 {
        return Err(io::Error::from_raw_os_error(libc::ENXIO));
    }
    Ok(name)
}

/// Ends each `scutil` that ranks a built-in interface and has lost its parent, which is what
/// a helper that was killed leaves. One that somebody runs in a terminal still has a parent.
pub fn release_orphans() {
    for unit in 0..=u8::MAX {
        let Ok(interface) = built_in(unit) else {
            continue;
        };
        let Ok(all) = assertions(&interface) else {
            continue;
        };
        for a in all {
            if a.process == "scutil" && a.pid > 1 && parent(a.pid) == Some(1) {
                log!("ending orphaned rank", interface = interface, pid = a.pid);
                // SAFETY: kill has no preconditions.
                unsafe { libc::kill(a.pid, libc::SIGKILL) };
            }
        }
    }
}

fn parent(pid: libc::pid_t) -> Option<libc::pid_t> {
    // SAFETY: proc_bsdinfo is plain data, for which all zeroes is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is live and of the stated size.
    let n =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (n == size).then_some(info.pbi_ppid as libc::pid_t)
}

/// Ends the `scutil` of a helper that was killed. Without this it would rank the next
/// interface of the same name. The caller makes sure that the interface is andeth's.
pub fn release_leftover(interface: &str) -> io::Result<()> {
    for a in assertions(interface)? {
        if a.process == "scutil" && a.pid > 1 {
            log!("ending leftover rank", interface = interface, pid = a.pid);
            // SAFETY: kill has no preconditions.
            unsafe { libc::kill(a.pid, libc::SIGKILL) };
        }
    }
    Ok(())
}

fn scutil(interface: &str) -> Command {
    let mut command = Command::new(SCUTIL);
    command
        .env_clear()
        .stdin(Stdio::null())
        .args(["--rank", interface]);
    command
}

fn assertions(interface: &str) -> io::Result<Vec<Assertion>> {
    let output = scutil(interface).arg("show").output()?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse)
        .collect())
}

/// Reads "1. scutil [4711] First [1]".
fn parse(line: &str) -> Option<Assertion> {
    let (_, rest) = line.split_once(". ")?;
    let (process, rest) = rest.split_once(" [")?;
    let (pid, rest) = rest.split_once("] ")?;
    Some(Assertion {
        process: process.to_owned(),
        pid: pid.parse().ok()?,
        rank: rest.split(' ').next()?.to_owned(),
    })
}

/// Source: the description of each rank in configd's `SCNetworkConfigurationPrivate.h`.
fn primary_rank(routing: Routing) -> Option<&'static str> {
    match routing {
        Routing::Automatic => None,
        Routing::Always => Some("First"),
        Routing::Never => Some("Never"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_scutil_prints() {
        assert_eq!(
            parse("1. scutil [4711] First [1]"),
            Some(Assertion {
                process: "scutil".into(),
                pid: 4711,
                rank: "First".into()
            })
        );
        assert_eq!(parse("feth0 rank assertion count 1"), None);
        assert_eq!(parse("No rank assertions"), None);
        assert_eq!(parse("1. scutil [x] First [1]"), None);
    }

    #[test]
    fn only_an_interface_that_exists_is_built_in() {
        assert_eq!(built_in(0).unwrap(), "en0");
        assert_eq!(built_in(250).unwrap_err().raw_os_error(), Some(libc::ENXIO));
    }

    #[test]
    fn a_process_has_its_parent() {
        // SAFETY: neither call has preconditions.
        let (me, mine) = unsafe { (libc::getpid(), libc::getppid()) };
        assert_eq!(parent(me), Some(mine));
    }

    #[test]
    fn automatic_sets_nothing() {
        assert_eq!(primary_rank(Routing::Automatic), None);
        let mut rank = Rank::new("feth999");
        rank.set(Routing::Automatic).unwrap();
        assert!(rank.holder.is_none());
    }

    /// Only root may set a rank, so here the request cannot take effect.
    #[test]
    fn a_rank_macos_does_not_take_is_an_error_and_leaves_no_process() {
        let _spawning = crate::SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: geteuid has no preconditions and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let mut rank = Rank::new("feth999");
        assert!(rank.set(Routing::Always).is_err());
        assert!(rank.holder.is_none());
    }
}
