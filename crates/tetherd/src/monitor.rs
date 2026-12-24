//! Watches every connection the Mac could use for the internet, and says when another one
//! would serve better than the one in use.
//!
//! Each link is measured with echo requests that leave through that link only, so nothing
//! has to be switched to compare them. How they are compared is in `pivot_links`.

use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use pivot_links::{
    ANCHORS, Candidate, Flow, History, INTERVAL, Judge, Names, Pace, REPLY_WAIT, aims, near,
    primary, reached, turn, without_slow,
};
pub use pivot_links::{LinkReport, Recommendation, Report, Target};
use tracing::{debug, info, warn};

use crate::consts::{ICMP_ECHO, ICMP_ECHOREPLY, ICMP_MINLEN};
use crate::helper;
use crate::supervisor::Shared;

struct Link {
    index: u32,
    socket: OwnedFd,
    history: History,
}

/// Runs until the supervisor is told to quit.
pub fn run(shared: &Arc<Shared>, helper: &helper::Shared) {
    let mut links: HashMap<String, Link> = HashMap::new();
    let mut judge = Judge::default();
    let mut pace = Pace::default();
    let mut round: u16 = 0;
    let names = Arc::new(Names::default());
    let watched = shared.clone();
    names.keep_fresh(move || watched.quitting());
    let mut tried = (None, 0);
    let mut switches = 0;
    let mut preference_error = None;
    let mut choosing = false;
    while !shared.quitting() {
        let started = Instant::now();
        let input = shared.monitor_input();
        if input.switches != switches {
            switches = input.switches;
            judge.rest(started);
        }
        // Asking tetherd to choose is asking for the best connection now, not after a rest.
        if input.auto_switch && !choosing {
            judge.wake();
        }
        choosing = input.auto_switch;
        let wanted = input.prefer.as_deref().and_then(unit);
        if helper.preferred() != wanted && tried != (wanted, input.switches) {
            tried = (wanted, input.switches);
            // A helper that cannot take the request has no preference to drop either.
            let result = helper.prefer(wanted);
            preference_error = result
                .err()
                .filter(|_| wanted.is_some())
                .map(|e| format!("{e:#}"));
            match &preference_error {
                None => info!(interface = ?input.prefer, "preference set"),
                Some(error) => warn!(error, "preference not set"),
            }
        }
        if wanted.is_none() {
            preference_error = None;
        }
        let aims = aims(&names);
        for link in links.values_mut() {
            link.history.keep_only(&aims);
        }

        let (candidates, flows) = candidates(input.phone.as_deref());
        links.retain(|name, link| {
            candidates
                .iter()
                .any(|c| c.name == *name && c.index == link.index)
        });
        for c in &candidates {
            if !links.contains_key(&c.name) {
                match open(c.index) {
                    Ok(socket) => {
                        links.insert(
                            c.name.clone(),
                            Link {
                                index: c.index,
                                socket,
                                history: History::default(),
                            },
                        );
                    }
                    Err(e) => debug!(interface = c.name, error = %e, "cannot probe"),
                }
            }
        }

        round = round.wrapping_add(1);
        probe(&mut links, &turn(&aims, round), round);
        let primary = primary(&candidates);
        let histories: Vec<&History> = links.values().map(|l| &l.history).collect();
        let reached = reached(&aims, &histories);
        let mut reports: Vec<LinkReport> = links
            .iter()
            .map(|(name, link)| {
                let primary = primary.as_deref() == Some(name);
                link.history.report(name, primary, &reached)
            })
            .collect();
        reports.sort_by(|a, b| a.interface.cmp(&b.interface));
        let allowed = |interface: &str| {
            input.phone_allowed
                || input.phone.as_deref() != Some(interface)
                || primary.as_deref() == Some(interface)
        };
        // Someone who chooses for themselves is not helped by it, and it takes data.
        let checks = input.auto_switch && input.check_speed;
        let links: Vec<(Candidate, Flow)> = candidates
            .iter()
            .filter(|c| allowed(&c.name))
            .map(|c| (c.clone(), flows.get(&c.name).copied().unwrap_or_default()))
            .collect();
        let faster = if checks {
            pace.round(&links, &mut reports, Instant::now())
        } else {
            pace.stop();
            None
        };
        let eligible: Vec<LinkReport> = without_slow(&reports)
            .into_iter()
            .filter(|l| allowed(&l.interface))
            .collect();
        let steadier = judge.decide(&eligible, Instant::now()).filter(|advice| {
            !checks || advice.urgent || pace.allows(&advice.interface, &links, Instant::now())
        });
        let mut recommendation = faster.map(Recommendation::faster).or(steadier);
        if input.auto_switch
            && let Some(advice) = recommendation.take()
        {
            let cost = |wanted: &dyn Fn(&LinkReport) -> bool| {
                let found = reports.iter().find(|l| wanted(l));
                found.map(|l| (l.cost_us, l.recent_us))
            };
            info!(
                interface = advice.interface,
                urgent = advice.urgent,
                from = ?cost(&|l| l.primary),
                to = ?cost(&|l| l.interface == advice.interface),
                slow = ?reports.iter().find(|l| l.primary).and_then(|l| l.limited_bps),
                "switching by itself"
            );
            shared.route_to(Some(&advice.interface));
        }
        shared.set_report(Some(Report {
            target: aims
                .iter()
                .max_by_key(|aim| aim.kind.weight())
                .map_or_else(|| Target::from(&near()), Target::from),
            targets: reached.iter().map(|aim| Target::from(*aim)).collect(),
            links: reports,
            recommendation,
            preferred: helper.preferred().map(|unit| format!("en{unit}")),
            preference_error: preference_error.clone(),
        }));
        thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
}

/// The unit of a built-in interface's name.
pub fn unit(interface: &str) -> Option<u8> {
    let digits = interface.strip_prefix("en")?;
    let plain = !digits.is_empty() && !digits.starts_with('+') && digits == digits.trim();
    let canonical = digits == "0" || !digits.starts_with('0');
    (plain && canonical).then(|| digits.parse().ok()).flatten()
}

/// Sends one echo request per link to each target, and one more to another host on a link
/// that has gone quiet, then collects the replies.
fn probe(links: &mut HashMap<String, Link>, targets: &[Ipv4Addr], round: u16) {
    let anchor = ANCHORS[1];
    let sent = Instant::now();
    let mut waiting = 0;
    for link in links.values() {
        for &target in targets {
            if send(&link.socket, target, link.index, round).is_ok() {
                waiting += 1;
            }
        }
        if link.history.is_quiet() && !targets.contains(&anchor) {
            let _ = send(&link.socket, anchor, link.index, round);
        }
    }
    let mut answers: HashMap<(String, Ipv4Addr), u32> = HashMap::new();
    let mut heard: HashSet<String> = HashSet::new();
    while waiting > 0 {
        let left = REPLY_WAIT.saturating_sub(sent.elapsed());
        if left.is_zero() {
            break;
        }
        let mut fds: Vec<libc::pollfd> = links
            .values()
            .map(|l| libc::pollfd {
                fd: l.socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // SAFETY: the pointer and the count describe the live vector.
        let ready = unsafe {
            libc::poll(
                fds.as_mut_ptr(),
                fds.len() as libc::nfds_t,
                left.as_millis() as libc::c_int,
            )
        };
        if ready <= 0 {
            break;
        }
        for (name, link) in links.iter() {
            while let Some(from) = receive(&link.socket, link.index, round) {
                let took = sent.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                heard.insert(name.clone());
                let key = (name.clone(), from);
                if targets.contains(&from) && !answers.contains_key(&key) {
                    answers.insert(key, took);
                    waiting -= 1;
                }
            }
        }
    }
    for (name, link) in links.iter_mut() {
        let replies: Vec<(Ipv4Addr, Option<u32>)> = targets
            .iter()
            .map(|&target| (target, answers.get(&(name.clone(), target)).copied()))
            .collect();
        link.history.record(&replies, heard.contains(name));
    }
}

/// A socket for echo requests that uses one interface only. macOS lets any user open one.
fn open(index: u32) -> io::Result<OwnedFd> {
    // SAFETY: socket has no preconditions.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, libc::IPPROTO_ICMP) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor is new and owned by nothing else.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    let index = index as libc::c_int;
    // SAFETY: the option value is a live c_int of the stated size.
    let bound = unsafe {
        libc::setsockopt(
            fd,
            libc::IPPROTO_IP,
            libc::IP_BOUND_IF,
            (&raw const index).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    // SAFETY: fcntl with these commands has no preconditions.
    let nonblocking = unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) };
    if bound < 0 || nonblocking < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(socket)
}

fn send(socket: &OwnedFd, to: Ipv4Addr, index: u32, round: u16) -> io::Result<()> {
    let packet = echo_request(index, round);
    let address = libc::sockaddr_in {
        sin_len: size_of::<libc::sockaddr_in>() as u8,
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: 0,
        sin_addr: libc::in_addr {
            s_addr: u32::from(to).to_be(),
        },
        sin_zero: [0; 8],
    };
    // SAFETY: the buffer and the address are live and of the stated sizes.
    let n = unsafe {
        libc::sendto(
            socket.as_raw_fd(),
            packet.as_ptr().cast(),
            packet.len(),
            0,
            (&raw const address).cast(),
            size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// The sender of the next reply to this round's request, if one is waiting.
fn receive(socket: &OwnedFd, index: u32, round: u16) -> Option<Ipv4Addr> {
    loop {
        let mut bytes = [0u8; 128];
        // SAFETY: sockaddr_in is plain data, for which all zeroes is a valid value.
        let mut from: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_in>() as libc::socklen_t;
        // SAFETY: the buffer and the address are live and of the stated sizes.
        let n = unsafe {
            libc::recvfrom(
                socket.as_raw_fd(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                0,
                (&raw mut from).cast(),
                &mut len,
            )
        };
        if n < 0 {
            return None;
        }
        if is_reply(&bytes[..n as usize], index, round) {
            return Some(Ipv4Addr::from(u32::from_be(from.sin_addr.s_addr)));
        }
    }
}

/// Layout from RFC 792, "Echo or Echo Reply Message": type, code, checksum, identifier and
/// sequence number, two bytes each after the first two, then data that the reply repeats.
///
/// macOS gives every reply to every socket of this kind, whatever interface it is bound to.
/// The identifier is the interface's index, so that a link counts only its own replies.
fn echo_request(index: u32, round: u16) -> [u8; PROBE_LEN] {
    let mut packet = [0; PROBE_LEN];
    packet[0] = ICMP_ECHO;
    packet[4..6].copy_from_slice(&(index as u16).to_be_bytes());
    packet[6..8].copy_from_slice(&round.to_be_bytes());
    packet[ICMP_MINLEN..].copy_from_slice(MARK);
    let sum = checksum(&packet);
    packet[2..4].copy_from_slice(&sum.to_be_bytes());
    packet
}

/// Tells this program's requests from another's on the same host.
const MARK: &[u8; 6] = b"andeth";
const PROBE_LEN: usize = ICMP_MINLEN + MARK.len();

/// macOS hands over the IP header too, whose first byte holds its length in 32-bit words
/// (RFC 791, "Internet Header Format").
fn is_reply(bytes: &[u8], index: u32, round: u16) -> bool {
    let header = match bytes.first() {
        Some(first) if first >> 4 == 4 => usize::from(first & 0x0f) * 4,
        _ => 0,
    };
    let Some(message) = bytes.get(header..header + PROBE_LEN) else {
        return false;
    };
    message[0] == ICMP_ECHOREPLY
        && message[4..6] == (index as u16).to_be_bytes()
        && message[6..8] == round.to_be_bytes()
        && message[ICMP_MINLEN..] == *MARK
}

/// The one's complement of the one's complement sum of the 16-bit words (RFC 792).
fn checksum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = bytes
        .chunks(2)
        .map(|pair| u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)])))
        .sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Built-in interfaces and the phone's, if they are up and have an address of their own, and
/// what each interface has moved.
fn candidates(phone: Option<&str>) -> (Vec<Candidate>, HashMap<String, Flow>) {
    let mut list = std::ptr::null_mut();
    // SAFETY: the out-pointer is live.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return (Vec::new(), HashMap::new());
    }
    let mut found: Vec<Candidate> = Vec::new();
    let mut flows = HashMap::new();
    let mut next = list;
    // SAFETY: the list is valid until freeifaddrs, and each entry's pointers are null or live.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        let up = libc::IFF_UP | libc::IFF_RUNNING;
        if entry.ifa_flags & up as u32 != up as u32 || entry.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: checked for null above.
        let family = i32::from(unsafe { (*entry.ifa_addr).sa_family });
        // SAFETY: the name is a live NUL-terminated string.
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }
            .to_string_lossy()
            .into_owned();
        if family == libc::AF_LINK {
            // SAFETY: the data of an AF_LINK entry is null or a live if_data.
            if let Some(data) = unsafe { entry.ifa_data.cast::<libc::if_data>().as_ref() } {
                let flow = Flow {
                    received: data.ifi_ibytes.into(),
                    sent: data.ifi_obytes.into(),
                };
                flows.insert(name, flow);
            }
            continue;
        }
        if family != libc::AF_INET {
            continue;
        }
        // SAFETY: an AF_INET address is a sockaddr_in.
        let raw = unsafe {
            (*entry.ifa_addr.cast::<libc::sockaddr_in>())
                .sin_addr
                .s_addr
        };
        let address = Ipv4Addr::from(u32::from_be(raw));
        let wanted = unit(&name).is_some() || phone == Some(name.as_str());
        if !wanted || address.is_link_local() || found.iter().any(|c| c.name == name) {
            continue;
        }
        // SAFETY: the name is a live NUL-terminated string.
        let index = unsafe { libc::if_nametoindex(entry.ifa_name) };
        found.push(Candidate {
            name,
            index,
            address,
        });
    }
    // SAFETY: the list came from getifaddrs and is not used again.
    unsafe { libc::freeifaddrs(list) };
    (found, flows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_built_in_names_have_a_unit() {
        assert_eq!(unit("en0"), Some(0));
        assert_eq!(unit("en13"), Some(13));
        for bad in [
            "en", "en-1", "en+1", "en01", "en256", "feth0", "en1 ", "utun1",
        ] {
            assert_eq!(unit(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_echo_request_checks_out_and_its_reply_is_recognised() {
        let request = echo_request(12, 7);
        assert_eq!(checksum(&request), 0);
        let mut reply = request;
        reply[0] = ICMP_ECHOREPLY;
        assert!(is_reply(&reply, 12, 7));
        assert!(!is_reply(&reply, 12, 8));
        assert!(!is_reply(&reply, 13, 7), "another link's reply");
        assert!(!is_reply(&request, 12, 7));
        let mut with_header = vec![0x45; 20];
        with_header.extend_from_slice(&reply);
        assert!(is_reply(&with_header, 12, 7));
        assert!(!is_reply(&with_header[..24], 12, 7));
        assert!(!is_reply(&[], 12, 7));
        let mut other = reply;
        other[ICMP_MINLEN] = b'x';
        assert!(!is_reply(&other, 12, 7), "another program's reply");
    }

    /// Needs no network: nothing is sent.
    #[test]
    fn loopback_is_never_a_candidate() {
        assert!(candidates(None).0.iter().all(|c| c.name != "lo0"));
    }
}
