//! Echo requests that leave through one connection.

use std::net::Ipv4Addr;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::Instant;

use pivot_links::REPLY_WAIT;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ICMP_ECHO_REPLY, IP_SUCCESS, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho2Ex,
};

/// Asks every pair of source and target at once. Each answer is the time in microseconds, or
/// nothing if none came.
pub fn ask(pairs: &[(Ipv4Addr, Ipv4Addr)]) -> Vec<Option<u32>> {
    thread::scope(|scope| {
        let asked: Vec<_> = pairs
            .iter()
            .map(|&(from, to)| scope.spawn(move || echo(from, to)))
            .collect();
        asked
            .into_iter()
            .map(|thread| thread.join().ok().flatten())
            .collect()
    })
}

/// A packet whose source address is given leaves through the interface that has the address:
/// Windows looks its route up among that interface's routes only. This is the strong host
/// model, the default since Windows Vista.
fn echo(from: Ipv4Addr, to: Ipv4Addr) -> Option<u32> {
    const DATA: &[u8; 5] = b"pivot";
    // Room for the reply, its data and an ICMP error, with the alignment they need.
    let mut buffer = [0u64; 32];
    let sent = Instant::now();
    // SAFETY: the handle is closed once, and the data and the buffer are live and of the
    // stated sizes until the call returns, because it is given no event to signal.
    let replies = unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let replies = IcmpSendEcho2Ex(
            handle,
            null_mut(),
            None,
            null(),
            u32::from_ne_bytes(from.octets()),
            u32::from_ne_bytes(to.octets()),
            DATA.as_ptr().cast(),
            DATA.len() as u16,
            null(),
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            REPLY_WAIT.as_millis() as u32,
        );
        IcmpCloseHandle(handle);
        replies
    };
    // Windows gives whole milliseconds, too coarse for the jitter of a good connection.
    let took = sent.elapsed();
    if replies == 0 || took > REPLY_WAIT {
        return None;
    }
    // SAFETY: a reply was written to the start of the buffer, which is aligned for it.
    let reply = unsafe { &*buffer.as_ptr().cast::<ICMP_ECHO_REPLY>() };
    let answered = reply.Status == IP_SUCCESS && reply.Address.to_ne_bytes() == to.octets();
    answered.then_some(took.as_micros() as u32)
}
