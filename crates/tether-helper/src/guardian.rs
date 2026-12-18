//! Two processes, so that killing either one still removes the interfaces.
//!
//! The worker does everything. The guardian only waits for it, and cleans up after it if it
//! died. The worker watches a pipe whose other end only the guardian holds, and stops when
//! that closes.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};

use crate::log;

static WORKER: AtomicI32 = AtomicI32::new(0);

pub enum Role {
    /// Holds the pipe that closes when the guardian dies.
    Worker(OwnedFd),
    Guardian {
        worker: libc::pid_t,
        /// Kept open for as long as the guardian lives.
        _alive: OwnedFd,
    },
}

extern "C" fn forward(signal: libc::c_int) {
    let worker = WORKER.load(SeqCst);
    if worker > 0 {
        // SAFETY: kill is async-signal-safe.
        unsafe { libc::kill(worker, signal) };
    }
}

/// Must be called before any thread is started.
pub fn split() -> io::Result<Role> {
    let mut fds = [0; 2];
    // SAFETY: the process has one thread, so fork leaves the child in a consistent state. The
    // descriptors are fresh and each is owned once per process.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) < 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let (read, write) = (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]));
        match libc::fork() {
            -1 => Err(io::Error::last_os_error()),
            0 => {
                drop(write);
                // A terminal signals the whole group; the guardian forwards what is for us.
                libc::setpgid(0, 0);
                Ok(Role::Worker(read))
            }
            worker => {
                drop(read);
                Ok(Role::Guardian {
                    worker,
                    _alive: write,
                })
            }
        }
    }
}

/// Waits for the worker. Returns whether it ended by itself with success.
pub fn watch(worker: libc::pid_t) -> io::Result<bool> {
    WORKER.store(worker, SeqCst);
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only loads an atomic and calls kill.
        unsafe { libc::signal(signal, forward as extern "C" fn(libc::c_int) as usize) };
    }
    let mut status = 0;
    loop {
        // SAFETY: the out-pointer is live.
        if unsafe { libc::waitpid(worker, &mut status, 0) } == worker {
            break;
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    WORKER.store(0, SeqCst);
    let clean = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
    if !clean {
        log!("worker died", status = status);
    }
    Ok(clean)
}

/// True once the guardian is gone. Never blocks.
pub fn guardian_gone(pipe: &OwnedFd) -> bool {
    let mut p = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live pollfd.
    unsafe { libc::poll(&mut p, 1, 0) > 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        // SAFETY: fresh descriptors, each owned once.
        unsafe {
            assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
            for fd in fds {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
        }
    }

    #[test]
    fn deaths_are_noticed() {
        let _spawning = crate::SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
        let (read, write) = pipe();
        assert!(!guardian_gone(&read));
        drop(write);
        assert!(guardian_gone(&read));

        let spawn = |script: &str| {
            std::process::Command::new("/bin/sh")
                .args(["-c", script])
                .spawn()
                .unwrap()
                .id() as libc::pid_t
        };
        assert!(watch(spawn("exit 0")).unwrap());
        assert!(!watch(spawn("exit 3")).unwrap());
        assert!(!watch(spawn("kill -9 $$")).unwrap());
    }
}
