//! Moves frames between a BPF device and the relay socket.

use std::io::{self, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread::{self, JoinHandle};

use andeth_proto::Counters;
use andeth_proto::frames::{self, FrameReader};

use crate::bpf::{Bpf, Records};
use crate::log;

const READ_BUFFER: usize = 256 * 1024;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    to_host: AtomicU64,
    from_host: AtomicU64,
    dropped: AtomicU64,
}

pub struct Relay {
    socket: UnixStream,
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Relay {
    pub fn start(bpf: Bpf, socket: UnixStream) -> io::Result<Self> {
        let bpf = Arc::new(bpf);
        let shared = Arc::new(Shared::default());
        let up = {
            let (bpf, shared, socket) = (bpf.clone(), shared.clone(), socket.try_clone()?);
            thread::Builder::new()
                .name("from-host".into())
                .spawn(move || finish("from-host", &shared, from_host(&bpf, socket, &shared)))?
        };
        let mut relay = Self {
            socket,
            shared,
            threads: vec![up],
        };
        let (shared, socket) = (relay.shared.clone(), relay.socket.try_clone()?);
        relay.threads.push(
            thread::Builder::new()
                .name("to-host".into())
                .spawn(move || finish("to-host", &shared, to_host(&bpf, socket, &shared)))?,
        );
        Ok(relay)
    }

    pub fn counters(&self) -> Counters {
        Counters {
            to_host: self.shared.to_host.load(Relaxed),
            from_host: self.shared.from_host.load(Relaxed),
            dropped: self.shared.dropped.load(Relaxed),
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // Wakes a thread blocked on the socket. It fails only if the peer has closed already.
        let _ = self.socket.shutdown(Shutdown::Both);
        for t in self.threads.drain(..) {
            if t.join().is_err() {
                log!("relay thread panicked");
            }
        }
    }
}

fn finish(name: &str, shared: &Shared, result: io::Result<()>) {
    let asked = shared.stop.swap(true, Relaxed);
    match result {
        Err(e) if !asked => log!("relay stopped", thread = name, error = e),
        _ => log!("relay stopped", thread = name),
    }
}

fn from_host(bpf: &Bpf, mut socket: UnixStream, shared: &Shared) -> io::Result<()> {
    let mut read = vec![0; bpf.buffer_len];
    let mut out = Vec::with_capacity(bpf.buffer_len);
    while !shared.stop.load(Relaxed) {
        let n = match bpf.read(&mut read) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        out.clear();
        for record in Records::new(&read[..n]) {
            let sent = record.is_some_and(|frame| frames::push(&mut out, frame));
            let counter = if sent {
                &shared.from_host
            } else {
                &shared.dropped
            };
            counter.fetch_add(1, Relaxed);
        }
        socket.write_all(&out)?;
    }
    Ok(())
}

fn to_host(bpf: &Bpf, mut socket: UnixStream, shared: &Shared) -> io::Result<()> {
    let mut reader = FrameReader::new(READ_BUFFER);
    while !shared.stop.load(Relaxed) {
        match reader.fill(&mut socket) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        while let Some(frame) = reader.next()? {
            match bpf.write(frame) {
                Ok(()) => shared.to_host.fetch_add(1, Relaxed),
                Err(e) if transient(&e) => shared.dropped.fetch_add(1, Relaxed),
                Err(e) => return Err(e),
            };
        }
    }
    Ok(())
}

/// Conditions a network card would answer by dropping the packet.
fn transient(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOBUFS | libc::ENETDOWN | libc::EMSGSIZE | libc::EINTR)
    )
}
