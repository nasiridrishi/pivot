//! Passing one descriptor over a Unix socket.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

/// Large enough for one descriptor, and aligned for `cmsghdr`.
#[repr(C, align(8))]
struct Control([u8; 64]);

pub fn send(to: &UnixStream, bytes: &[u8], fd: Option<BorrowedFd>) -> io::Result<()> {
    let mut control = Control([0; 64]);
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr() as *mut _,
        iov_len: bytes.len(),
    };
    // SAFETY: the header points at live local buffers, the control buffer is aligned and
    // larger than CMSG_SPACE of one descriptor, and CMSG_FIRSTHDR is non-null for it.
    let sent = unsafe {
        let mut m: libc::msghdr = zeroed();
        m.msg_iov = &mut iov;
        m.msg_iovlen = 1;
        if let Some(fd) = fd {
            m.msg_control = control.0.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32);
            let c = libc::CMSG_FIRSTHDR(&m);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32);
            libc::CMSG_DATA(c)
                .cast::<RawFd>()
                .write_unaligned(fd.as_raw_fd());
        }
        libc::sendmsg(to.as_raw_fd(), &m, 0)
    };
    match sent {
        n if n < 0 => Err(io::Error::last_os_error()),
        n if n as usize == bytes.len() => Ok(()),
        _ => Err(io::ErrorKind::WriteZero.into()),
    }
}

/// Fills `bytes` from one message. Descriptors beyond the first are not expected.
pub fn receive(from: &UnixStream, bytes: &mut [u8]) -> io::Result<Option<OwnedFd>> {
    let mut control = Control([0; 64]);
    let mut iov = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: as in `send`. A descriptor found in the control data was just installed in
    // this process by the kernel and nothing else owns it.
    let (got, flags, fd) = unsafe {
        let mut m: libc::msghdr = zeroed();
        m.msg_iov = &mut iov;
        m.msg_iovlen = 1;
        m.msg_control = control.0.as_mut_ptr().cast();
        m.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32);
        let got = libc::recvmsg(from.as_raw_fd(), &mut m, 0);
        let mut fd = None;
        if got >= 0 {
            let c = libc::CMSG_FIRSTHDR(&m);
            if !c.is_null()
                && (*c).cmsg_level == libc::SOL_SOCKET
                && (*c).cmsg_type == libc::SCM_RIGHTS
                && (*c).cmsg_len >= libc::CMSG_LEN(size_of::<RawFd>() as u32)
            {
                let raw = libc::CMSG_DATA(c).cast::<RawFd>().read_unaligned();
                fd = Some(OwnedFd::from_raw_fd(raw));
            }
        }
        (got, m.msg_flags, fd)
    };
    if got < 0 {
        return Err(io::Error::last_os_error());
    }
    if flags & libc::MSG_CTRUNC != 0 {
        return Err(io::Error::other("descriptor was truncated"));
    }
    if got as usize != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(fd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsFd;

    #[test]
    fn a_passed_descriptor_works() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut near, far) = UnixStream::pair().unwrap();
        send(&a, &[7; 64], Some(far.as_fd())).unwrap();
        drop(far);
        let mut bytes = [0; 64];
        let fd = receive(&b, &mut bytes).unwrap().unwrap();
        assert_eq!(bytes, [7; 64]);
        near.write_all(b"hi").unwrap();
        let mut out = [0; 2];
        UnixStream::from(fd).read_exact(&mut out).unwrap();
        assert_eq!(&out, b"hi");
    }

    #[test]
    fn no_descriptor_is_none() {
        let (a, b) = UnixStream::pair().unwrap();
        send(&a, &[1; 8], None).unwrap();
        assert!(receive(&b, &mut [0; 8]).unwrap().is_none());
    }

    #[test]
    fn a_closed_peer_is_an_error() {
        let (a, b) = UnixStream::pair().unwrap();
        drop(a);
        assert!(receive(&b, &mut [0; 8]).is_err());
    }
}
