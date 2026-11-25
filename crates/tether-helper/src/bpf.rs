//! One BPF device attached to one interface.

use std::ffi::CString;
use std::io;
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use crate::consts::{BIOCSSEESENT, BPF_ALIGNMENT};

const BUFFER_LEN: u32 = 256 * 1024;
/// Bounds how long a reader takes to notice it should stop.
const READ_TIMEOUT: libc::timeval = libc::timeval {
    tv_sec: 0,
    tv_usec: 250_000,
};
const MAX_DEVICES: u32 = 256;

pub struct Bpf {
    fd: OwnedFd,
    pub buffer_len: usize,
}

impl Bpf {
    pub fn attach(interface: &str) -> io::Result<Self> {
        let fd = open_free_device()?;
        let mut len = BUFFER_LEN;
        ioctl(&fd, libc::BIOCSBLEN, &mut len)?;
        let mut ifreq = [0u8; 32];
        ifreq[..interface.len()].copy_from_slice(interface.as_bytes());
        ioctl(&fd, libc::BIOCSETIF, &mut ifreq)?;
        ioctl(&fd, libc::BIOCIMMEDIATE, &mut 1u32)?;
        // Keeps the source address the phone wrote.
        ioctl(&fd, libc::BIOCSHDRCMPLT, &mut 1u32)?;
        // Frames written here must not come back.
        ioctl(&fd, BIOCSSEESENT, &mut 0u32)?;
        ioctl(&fd, libc::BIOCSRTIMEOUT, &mut { READ_TIMEOUT })?;
        Ok(Self {
            fd,
            buffer_len: len as usize,
        })
    }

    /// `buffer` must be `buffer_len` long: the kernel accepts no other size. Returns zero on
    /// timeout.
    pub fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the pointer and length describe a live buffer.
        let n = unsafe {
            libc::read(
                self.fd.as_raw_fd(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
            )
        };
        usize::try_from(n).map_err(|_| io::Error::last_os_error())
    }

    pub fn write(&self, frame: &[u8]) -> io::Result<()> {
        // SAFETY: the pointer and length describe a live buffer.
        let n = unsafe { libc::write(self.fd.as_raw_fd(), frame.as_ptr().cast(), frame.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn open_free_device() -> io::Result<OwnedFd> {
    for i in 0..MAX_DEVICES {
        let path = CString::new(format!("/dev/bpf{i}"))?;
        // SAFETY: the path is a valid C string and the descriptor is owned by nothing else.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd >= 0 {
            // SAFETY: as above.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EBUSY) {
            return Err(error);
        }
    }
    Err(io::Error::other("every BPF device is busy"))
}

fn ioctl<T>(fd: &OwnedFd, request: libc::c_ulong, arg: &mut T) -> io::Result<()> {
    // SAFETY: each request above is paired with the type its number encodes.
    let r = unsafe { libc::ioctl(fd.as_raw_fd(), request, arg as *mut T) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Splits one BPF read into frames. `None` marks a record that was cut short.
pub struct Records<'a> {
    rest: &'a [u8],
}

impl<'a> Records<'a> {
    pub fn new(read: &'a [u8]) -> Self {
        Self { rest: read }
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Option<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.len() < size_of::<libc::bpf_hdr>() {
            return None;
        }
        // SAFETY: the length was checked, and the read does not require alignment.
        let h: libc::bpf_hdr =
            unsafe { self.rest.as_ptr().cast::<libc::bpf_hdr>().read_unaligned() };
        let start = usize::from(h.bh_hdrlen);
        let end = start + h.bh_caplen as usize;
        let frame = self.rest.get(start..end);
        let step = end.next_multiple_of(BPF_ALIGNMENT).min(self.rest.len());
        self.rest = if frame.is_some() && step > 0 {
            &self.rest[step..]
        } else {
            &[]
        };
        Some(frame.filter(|_| h.bh_caplen == h.bh_datalen))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(frame: &[u8], datalen: u32) -> Vec<u8> {
        let mut r = vec![0; 8];
        r.extend((frame.len() as u32).to_ne_bytes());
        r.extend(datalen.to_ne_bytes());
        r.extend(18u16.to_ne_bytes());
        r.extend(frame);
        r
    }

    fn pad(mut r: Vec<u8>) -> Vec<u8> {
        r.resize(r.len().next_multiple_of(4), 0);
        r
    }

    #[test]
    fn several_records() {
        let mut read = [pad(record(&[1; 61], 61)), pad(record(&[2; 60], 60))].concat();
        read.extend(record(&[3; 63], 63));
        let frames: Vec<_> = Records::new(&read).map(Option::unwrap).collect();
        assert_eq!(frames, [&[1; 61][..], &[2; 60], &[3; 63]]);
    }

    #[test]
    fn a_shortened_record_is_marked_and_the_next_is_found() {
        let read = [pad(record(&[1; 60], 900)), pad(record(&[2; 60], 60))].concat();
        let frames: Vec<_> = Records::new(&read).collect();
        assert_eq!(frames, [None, Some(&[2; 60][..])]);
    }

    #[test]
    fn nonsense_never_panics_or_loops() {
        let good = [pad(record(&[1; 60], 60)), pad(record(&[2; 60], 60))].concat();
        for n in 0..good.len() {
            assert!(Records::new(&good[..n]).count() <= 2);
        }
        for i in 0..20 {
            let mut bad = good.clone();
            bad[i] = 0xff;
            assert!(Records::new(&bad).count() <= good.len());
        }
        assert!(Records::new(&[0; 4096]).count() <= 4096);
    }
}
