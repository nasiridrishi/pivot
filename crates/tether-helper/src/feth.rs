//! A pair of feth interfaces, destroyed on drop.

use std::ffi::{CStr, c_void};
use std::io;
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use crate::consts::*;
use crate::log;
use crate::record::Observed;

/// `struct ifreq`: a name and a 16-byte union.
#[repr(C)]
#[derive(Clone, Copy)]
struct IfReq {
    name: [u8; 16],
    data: [u8; 16],
}

/// `struct ifdrv`.
#[repr(C)]
struct IfDrv {
    name: [u8; 16],
    cmd: libc::c_ulong,
    len: libc::size_t,
    data: *mut c_void,
}

/// `struct if_fake_request` in XNU `bsd/net/if_fake_var.h`.
#[repr(C)]
struct IfFakeRequest {
    reserved: [u64; 4],
    peer: [u8; 128],
}

const _: () = assert!(size_of::<IfReq>() == 32);
const _: () = assert!(size_of::<IfDrv>() == 40);
const _: () = assert!(size_of::<IfFakeRequest>() == 160);

struct Sock(OwnedFd);

impl Sock {
    fn open() -> io::Result<Self> {
        // SAFETY: a fresh descriptor that nothing else owns.
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            Ok(Self(OwnedFd::from_raw_fd(fd)))
        }
    }

    fn ioctl<T>(&self, request: u64, arg: &mut T) -> io::Result<()> {
        // SAFETY: each request below is paired with the struct its number encodes.
        let r = unsafe { libc::ioctl(self.0.as_raw_fd(), request as libc::c_ulong, arg as *mut T) };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn request(name: &str) -> IfReq {
    IfReq {
        name: name_bytes(name),
        data: [0; 16],
    }
}

fn name_bytes(name: &str) -> [u8; 16] {
    let mut out = [0; 16];
    out[..name.len()].copy_from_slice(name.as_bytes());
    out
}

pub struct Feth {
    pub name: String,
}

impl Feth {
    /// The kernel picks the unit, so an interface another program created is never reused.
    pub fn create() -> io::Result<Self> {
        let mut r = request("feth");
        Sock::open()?.ioctl(SIOCIFCREATE, &mut r)?;
        let end = r.name.iter().position(|&c| c == 0).unwrap_or(16);
        let name = String::from_utf8_lossy(&r.name[..end]).into_owned();
        log!("created", interface = name);
        Ok(Self { name })
    }

    pub fn set_peer(&self, peer: &Feth) -> io::Result<()> {
        let mut fake = IfFakeRequest {
            reserved: [0; 4],
            peer: [0; 128],
        };
        fake.peer[..peer.name.len()].copy_from_slice(peer.name.as_bytes());
        let mut drv = IfDrv {
            name: name_bytes(&self.name),
            cmd: IF_FAKE_S_CMD_SET_PEER as libc::c_ulong,
            len: size_of::<IfFakeRequest>(),
            data: (&raw mut fake).cast(),
        };
        Sock::open()?.ioctl(SIOCSDRVSPEC, &mut drv)
    }

    pub fn set_mac(&self, mac: [u8; 6]) -> io::Result<()> {
        let mut r = request(&self.name);
        r.data[0] = mac.len() as u8;
        r.data[1] = libc::AF_LINK as u8;
        r.data[2..8].copy_from_slice(&mac);
        Sock::open()?.ioctl(SIOCSIFLLADDR, &mut r)
    }

    pub fn set_mtu(&self, mtu: u16) -> io::Result<()> {
        let mut r = request(&self.name);
        r.data[..4].copy_from_slice(&i32::from(mtu).to_ne_bytes());
        Sock::open()?.ioctl(SIOCSIFMTU, &mut r)
    }

    pub fn set_up(&self, up: bool) -> io::Result<()> {
        let sock = Sock::open()?;
        let mut r = request(&self.name);
        sock.ioctl(SIOCGIFFLAGS, &mut r)?;
        let mut flags = i16::from_ne_bytes([r.data[0], r.data[1]]);
        if up {
            flags |= libc::IFF_UP as i16;
        } else {
            flags &= !(libc::IFF_UP as i16);
        }
        r.data[..2].copy_from_slice(&flags.to_ne_bytes());
        sock.ioctl(SIOCSIFFLAGS, &mut r)
    }
}

/// `None` if there is no such interface or it is not a feth.
pub fn observe(name: &str) -> Option<Observed> {
    let mac = mac_of(name)?;
    let mut fake = IfFakeRequest {
        reserved: [0; 4],
        peer: [0; 128],
    };
    let mut drv = IfDrv {
        name: name_bytes(name),
        cmd: IF_FAKE_G_CMD_GET_PEER as libc::c_ulong,
        len: size_of::<IfFakeRequest>(),
        data: (&raw mut fake).cast(),
    };
    Sock::open().ok()?.ioctl(SIOCGDRVSPEC, &mut drv).ok()?;
    let end = fake.peer.iter().position(|&c| c == 0)?;
    Some(Observed {
        mac,
        peer: String::from_utf8_lossy(&fake.peer[..end]).into_owned(),
    })
}

fn mac_of(name: &str) -> Option<[u8; 6]> {
    // SAFETY: an AF_LINK address is a sockaddr_dl, whose data holds the name and then the
    // address.
    find_address(name, libc::AF_LINK, |address| unsafe {
        let dl = address.cast::<libc::sockaddr_dl>();
        if (*dl).sdl_alen != 6 {
            return None;
        }
        let start = (&raw const (*dl).sdl_data)
            .cast::<u8>()
            .add(usize::from((*dl).sdl_nlen));
        Some(start.cast::<[u8; 6]>().read_unaligned())
    })
}

pub fn has_ipv4(name: &str) -> bool {
    find_address(name, libc::AF_INET, |_| Some(())).is_some()
}

/// What `read` makes of the first address of this family on the interface that it accepts.
fn find_address<T>(
    name: &str,
    family: libc::c_int,
    read: impl Fn(*const libc::sockaddr) -> Option<T>,
) -> Option<T> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, which is walked once and freed once. `read` gets only
    // live addresses, and what it returns does not point into the list.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut found = None;
        let mut at = list;
        while let Some(entry) = at.as_ref() {
            let same = CStr::from_ptr(entry.ifa_name).to_bytes() == name.as_bytes();
            if same
                && let Some(address) = entry.ifa_addr.as_ref()
                && i32::from(address.sa_family) == family
            {
                found = read(entry.ifa_addr);
                if found.is_some() {
                    break;
                }
            }
            at = entry.ifa_next;
        }
        libc::freeifaddrs(list);
        found
    }
}

pub fn destroy(name: &str) -> io::Result<()> {
    Sock::open()?.ioctl(SIOCIFDESTROY, &mut request(name))
}

impl Drop for Feth {
    fn drop(&mut self) {
        match destroy(&self.name) {
            Ok(()) => log!("destroyed", interface = self.name),
            Err(e) => log!("DESTROY FAILED", interface = self.name, error = e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_interface_with_an_address_has_one() {
        assert!(has_ipv4("lo0"));
        assert!(!has_ipv4("feth999"));
    }
}
