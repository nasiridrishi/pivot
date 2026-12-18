//! Watches every connection the Mac could use for the internet, and says when another one
//! would serve better than the one in use.
//!
//! Each link is measured with echo requests that leave through that link only, so nothing
//! has to be switched to compare them. The intervals, the window and the margins below are
//! this program's own choices, not taken from any specification.

use std::collections::{HashMap, VecDeque};
use std::ffi::CStr;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::consts::{ICMP_ECHO, ICMP_ECHOREPLY, ICMP_MINLEN};
use crate::helper;
use crate::supervisor::Shared;

const INTERVAL: Duration = Duration::from_secs(2);
/// A reply that takes longer counts as lost.
const REPLY_WAIT: Duration = Duration::from_secs(1);
/// Two minutes of samples.
const WINDOW: usize = 60;
/// Fewer samples than this say too little to compare links.
const ENOUGH: u32 = 15;
/// A link that answers nothing for this many rounds is dead.
const DEAD_AFTER: u32 = 3;
/// Another link has to be better by this much, and by this share of the current cost.
const MARGIN_US: u32 = 30_000;
const MARGIN_PERCENT: u32 = 15;
/// What one percent of lost replies adds to a link's cost.
const LOSS_COST_US: u32 = 25_000;
/// How long another link has to stay better before it is recommended.
const SUSTAINED: Duration = Duration::from_secs(60);
/// After a switch, nothing is recommended for this long unless the link in use is dead.
const REST: Duration = Duration::from_secs(300);
const TAILSCALE_EVERY: Duration = Duration::from_secs(30);
const TAILSCALE_PATIENCE: Duration = Duration::from_secs(3);
const TAILSCALE: &[&str] = &[
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    "/opt/homebrew/bin/tailscale",
    "/usr/local/bin/tailscale",
];
/// Public resolvers that answer echo requests. They tell a dead link from a dead target, and
/// stand in for a target when none is known.
const ANCHORS: [Ipv4Addr; 2] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// The far end of the Tailscale tunnel that carries the most.
    Tailscale,
    /// An address from the settings.
    Chosen,
    Internet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub kind: TargetKind,
    pub address: String,
}

/// Times are in microseconds, over the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkReport {
    pub interface: String,
    /// Whether macOS sends default traffic through it.
    pub primary: bool,
    pub alive: bool,
    pub samples: u32,
    pub lost: u32,
    pub median_us: Option<u32>,
    /// Only one reply in twenty took longer.
    pub slow_us: Option<u32>,
    /// The mean change from one reply to the next.
    pub jitter_us: Option<u32>,
    /// Lower is better.
    pub cost_us: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recommendation {
    pub interface: String,
    /// The link in use has stopped answering.
    pub urgent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub target: Target,
    pub links: Vec<LinkReport>,
    pub recommendation: Option<Recommendation>,
    /// The built-in interface that the helper has put first.
    pub preferred: Option<String>,
    pub preference_error: Option<String>,
}

/// The replies of one link, newest last. `None` is a lost one.
#[derive(Default)]
struct Samples(VecDeque<Option<u32>>);

impl Samples {
    fn push(&mut self, sample: Option<u32>) {
        if self.0.len() == WINDOW {
            self.0.pop_front();
        }
        self.0.push_back(sample);
    }

    fn report(&self, interface: &str, primary: bool, alive: bool) -> LinkReport {
        let mut replies: Vec<u32> = self.0.iter().flatten().copied().collect();
        let samples = self.0.len() as u32;
        let lost = samples - replies.len() as u32;
        let steps: Vec<u32> = self
            .0
            .iter()
            .zip(self.0.iter().skip(1))
            .filter_map(|(a, b)| Some(a.as_ref()?.abs_diff(*b.as_ref()?)))
            .collect();
        let jitter_us = mean(&steps);
        replies.sort_unstable();
        let slow_us = rank(&replies, 95);
        let cost_us = slow_us.map(|slow| {
            let loss = (lost * 100 / samples.max(1)).saturating_mul(LOSS_COST_US);
            slow.saturating_add(jitter_us.unwrap_or(0))
                .saturating_add(loss)
        });
        LinkReport {
            interface: interface.to_owned(),
            primary,
            alive,
            samples,
            lost,
            median_us: rank(&replies, 50),
            slow_us,
            jitter_us,
            cost_us,
        }
    }
}

fn mean(values: &[u32]) -> Option<u32> {
    let sum: u64 = values.iter().map(|&v| u64::from(v)).sum();
    (!values.is_empty()).then(|| (sum / values.len() as u64) as u32)
}

/// The value that `percent` of the sorted values do not exceed.
fn rank(sorted: &[u32], percent: usize) -> Option<u32> {
    let index = (sorted.len() * percent).div_ceil(100).max(1) - 1;
    sorted.get(index).copied()
}

/// Remembers how long the link in use has been beaten, so that a brief lead recommends
/// nothing. Which link is ahead may change meanwhile: two better links that trade places
/// are still both better.
#[derive(Default)]
struct Judge {
    leading: Option<Instant>,
    resting_until: Option<Instant>,
}

impl Judge {
    fn rest(&mut self, now: Instant) {
        self.leading = None;
        self.resting_until = Some(now + REST);
    }

    fn decide(&mut self, links: &[LinkReport], now: Instant) -> Option<Recommendation> {
        let current = links.iter().find(|l| l.primary)?;
        let best = links
            .iter()
            .filter(|l| !l.primary && l.alive && l.samples >= ENOUGH)
            .filter_map(|l| Some((l, l.cost_us?)))
            .min_by_key(|&(_, cost)| cost);
        let Some((best, best_cost)) = best else {
            self.leading = None;
            return None;
        };
        if !current.alive {
            self.leading = None;
            return Some(Recommendation {
                interface: best.interface.clone(),
                urgent: true,
            });
        }
        let better = current.samples >= ENOUGH
            && current.cost_us.is_some_and(|cost| {
                let margin = MARGIN_US.max(cost / 100 * MARGIN_PERCENT);
                cost.saturating_sub(best_cost) > margin
            });
        if !better || self.resting_until.is_some_and(|until| now < until) {
            self.leading = None;
            return None;
        }
        let since = *self.leading.get_or_insert(now);
        (now.duration_since(since) >= SUSTAINED).then(|| Recommendation {
            interface: best.interface.clone(),
            urgent: false,
        })
    }
}

/// An interface that could carry default traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    name: String,
    index: u32,
    address: Ipv4Addr,
}

struct Link {
    index: u32,
    socket: OwnedFd,
    samples: Samples,
    /// Rounds in a row without any reply.
    quiet: u32,
}

/// Runs until the supervisor is told to quit.
pub fn run(shared: &Arc<Shared>, helper: &helper::Shared) {
    let mut links: HashMap<String, Link> = HashMap::new();
    let mut judge = Judge::default();
    let mut round: u16 = 0;
    let mut tunnel: Option<(Instant, Option<Ipv4Addr>)> = None;
    let mut target: Option<Ipv4Addr> = None;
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
            judge.resting_until = None;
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
        if !input.watch {
            links.clear();
            shared.set_report(None);
            thread::sleep(INTERVAL);
            continue;
        }

        if tunnel.is_none_or(|(at, _)| at.elapsed() > TAILSCALE_EVERY) {
            tunnel = Some((started, tailscale_endpoint()));
        }
        let chosen = input.important.as_deref().and_then(|h| h.parse().ok());
        let (kind, address) = match (chosen, tunnel.and_then(|(_, a)| a)) {
            (Some(a), _) => (TargetKind::Chosen, a),
            (None, Some(a)) => (TargetKind::Tailscale, a),
            (None, None) => (TargetKind::Internet, ANCHORS[0]),
        };
        if target != Some(address) {
            debug!(%address, ?kind, "measuring against a new target");
            target = Some(address);
            links.clear();
            judge = Judge::default();
        }

        let candidates = candidates(input.phone.as_deref());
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
                                samples: Samples::default(),
                                quiet: 0,
                            },
                        );
                    }
                    Err(e) => debug!(interface = c.name, error = %e, "cannot probe"),
                }
            }
        }

        round = round.wrapping_add(1);
        probe(&mut links, address, round);
        let primary = primary(&candidates);
        let mut reports: Vec<LinkReport> = links
            .iter()
            .map(|(name, link)| {
                link.samples.report(
                    name,
                    primary.as_deref() == Some(name),
                    link.quiet < DEAD_AFTER,
                )
            })
            .collect();
        reports.sort_by(|a, b| a.interface.cmp(&b.interface));
        let mut recommendation = if input.phone_allowed {
            judge.decide(&reports, Instant::now())
        } else {
            let allowed: Vec<LinkReport> = reports
                .iter()
                .filter(|l| l.primary || input.phone.as_deref() != Some(l.interface.as_str()))
                .cloned()
                .collect();
            judge.decide(&allowed, Instant::now())
        };
        if input.auto_switch
            && let Some(advice) = recommendation.take()
        {
            info!(
                interface = advice.interface,
                urgent = advice.urgent,
                "switching by itself"
            );
            shared.route_to(Some(&advice.interface));
        }
        shared.set_report(Some(Report {
            target: Target {
                kind,
                address: address.to_string(),
            },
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

/// Sends one echo request per link, and a second one to another host on a link that has
/// gone quiet, then collects the replies.
fn probe(links: &mut HashMap<String, Link>, target: Ipv4Addr, round: u16) {
    let anchor = ANCHORS
        .into_iter()
        .find(|a| *a != target)
        .unwrap_or(ANCHORS[1]);
    let sent = Instant::now();
    let mut waiting = 0;
    for link in links.values() {
        if send(&link.socket, target, link.index, round).is_ok() {
            waiting += 1;
        }
        if link.quiet > 0 {
            let _ = send(&link.socket, anchor, link.index, round);
        }
    }
    let mut answers: HashMap<&str, (Option<u32>, bool)> = HashMap::new();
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
                let answer = answers.entry(name.as_str()).or_default();
                answer.1 = true;
                if from == target && answer.0.is_none() {
                    answer.0 = Some(took);
                    waiting -= 1;
                }
            }
        }
    }
    let answers: HashMap<String, (Option<u32>, bool)> = answers
        .into_iter()
        .map(|(name, answer)| (name.to_owned(), answer))
        .collect();
    for (name, link) in links.iter_mut() {
        let (reply, any) = answers.get(name).copied().unwrap_or_default();
        link.samples.push(reply);
        link.quiet = if any { 0 } else { link.quiet + 1 };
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

/// Built-in interfaces and the phone's, if they are up and have an address of their own.
fn candidates(phone: Option<&str>) -> Vec<Candidate> {
    let mut list = std::ptr::null_mut();
    // SAFETY: the out-pointer is live.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Vec::new();
    }
    let mut found: Vec<Candidate> = Vec::new();
    let mut next = list;
    // SAFETY: the list is valid until freeifaddrs, and each entry's pointers are null or live.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        let up = libc::IFF_UP | libc::IFF_RUNNING;
        if entry.ifa_flags & up as u32 != up as u32 || entry.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: checked for null above.
        if i32::from(unsafe { (*entry.ifa_addr).sa_family }) != libc::AF_INET {
            continue;
        }
        // SAFETY: an AF_INET address is a sockaddr_in.
        let raw = unsafe {
            (*entry.ifa_addr.cast::<libc::sockaddr_in>())
                .sin_addr
                .s_addr
        };
        let address = Ipv4Addr::from(u32::from_be(raw));
        // SAFETY: the name is a live NUL-terminated string.
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }
            .to_string_lossy()
            .into_owned();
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
    found
}

/// The candidate that macOS routes default traffic through. Connecting a UDP socket sends
/// nothing; it only makes the kernel choose a route and a source address.
fn primary(candidates: &[Candidate]) -> Option<String> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(SocketAddrV4::new(ANCHORS[0], 53)).ok()?;
    let std::net::SocketAddr::V4(local) = socket.local_addr().ok()? else {
        return None;
    };
    candidates
        .iter()
        .find(|c| c.address == *local.ip())
        .map(|c| c.name.clone())
}

/// Where Tailscale sends the tunnel that matters most, if it goes there directly.
fn tailscale_endpoint() -> Option<Ipv4Addr> {
    let program = TAILSCALE
        .iter()
        .find(|p| std::path::Path::new(p).exists())?;
    let mut child = Command::new(program)
        .args(["status", "--json"])
        // Without this the app's own binary starts as the app, not as its command line.
        .env("TAILSCALE_BE_CLI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        io::Read::read_to_string(&mut output, &mut text).map(|_| text)
    });
    let deadline = Instant::now() + TAILSCALE_PATIENCE;
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(50));
    }
    endpoint(&reader.join().ok()?.ok()?)
}

/// Prefers a peer that routes a subnet, then one that is carrying traffic. A peer reached
/// through a relay has no address of its own to measure.
fn endpoint(status: &str) -> Option<Ipv4Addr> {
    let status: serde_json::Value = serde_json::from_str(status).ok()?;
    let mut peers: Vec<(bool, &String, Ipv4Addr)> = status
        .get("Peer")?
        .as_object()?
        .iter()
        .filter_map(|(key, peer)| {
            let routes = peer
                .get("PrimaryRoutes")
                .and_then(|r| r.as_array())
                .is_some_and(|r| !r.is_empty());
            let active = peer.get("Active").and_then(|a| a.as_bool()) == Some(true);
            let direct = peer.get("CurAddr")?.as_str()?;
            let address = direct.parse::<SocketAddrV4>().ok()?;
            (routes || active).then_some((!routes, key, *address.ip()))
        })
        .collect();
    peers.sort();
    peers.first().map(|&(_, _, address)| address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(values: &[Option<u32>]) -> Samples {
        let mut s = Samples::default();
        for v in values {
            s.push(*v);
        }
        s
    }

    fn link(interface: &str, primary: bool, values: &[Option<u32>]) -> LinkReport {
        samples(values).report(interface, primary, true)
    }

    #[test]
    fn a_window_is_summarised() {
        let r = link(
            "en0",
            true,
            &[Some(100), Some(300), None, Some(200), Some(200)],
        );
        assert_eq!((r.samples, r.lost), (5, 1));
        assert_eq!(r.median_us, Some(200));
        assert_eq!(r.slow_us, Some(300));
        assert_eq!(r.jitter_us, Some(100));
        assert_eq!(r.cost_us, Some(300 + 100 + 20 * LOSS_COST_US));
        let empty = link("en0", true, &[None, None]);
        assert_eq!((empty.median_us, empty.cost_us), (None, None));
    }

    #[test]
    fn the_window_forgets_old_samples() {
        let mut s = Samples::default();
        for i in 0..WINDOW as u32 + 10 {
            s.push(Some(i));
        }
        assert_eq!(s.0.len(), WINDOW);
        assert_eq!(s.0.front(), Some(&Some(10)));
    }

    /// The case that an average hides: a lower typical delay that keeps spiking.
    #[test]
    fn a_steady_link_beats_a_faster_one_that_spikes() {
        let steady = [Some(320_000); 30];
        let mut spiky = [Some(290_000); 30];
        for i in (0..30).step_by(4) {
            spiky[i] = Some(620_000);
        }
        let steady = link("en0", true, &steady);
        let spiky = link("en1", false, &spiky);
        assert!(spiky.median_us < steady.median_us);
        assert!(spiky.cost_us > steady.cost_us);
        let mut judge = Judge::default();
        let now = Instant::now();
        assert_eq!(judge.decide(&[steady, spiky], now + SUSTAINED * 2), None);
    }

    #[test]
    fn a_better_link_is_recommended_only_after_it_has_stayed_better() {
        let links = [
            link("en0", true, &[Some(400_000); 30]),
            link("en1", false, &[Some(300_000); 30]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        assert_eq!(judge.decide(&links, start), None);
        assert_eq!(judge.decide(&links, start + SUSTAINED / 2), None);
        assert_eq!(
            judge.decide(&links, start + SUSTAINED),
            Some(Recommendation {
                interface: "en1".into(),
                urgent: false
            })
        );
        let close = [
            link("en0", true, &[Some(310_000); 30]),
            link("en1", false, &[Some(300_000); 30]),
        ];
        assert_eq!(judge.decide(&close, start + SUSTAINED * 2), None);
        assert_eq!(judge.decide(&links, start + SUSTAINED * 2), None);
    }

    #[test]
    fn two_better_links_that_trade_places_are_still_recommended() {
        let current = link("en0", true, &[Some(520_000); 30]);
        let wifi_ahead = [
            current.clone(),
            link("en1", false, &[Some(400_000); 30]),
            link("feth0", false, &[Some(420_000); 30]),
        ];
        let phone_ahead = [
            current,
            link("en1", false, &[Some(420_000); 30]),
            link("feth0", false, &[Some(400_000); 30]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        assert_eq!(judge.decide(&wifi_ahead, start), None);
        assert_eq!(judge.decide(&phone_ahead, start + SUSTAINED / 2), None);
        assert_eq!(
            judge.decide(&wifi_ahead, start + SUSTAINED),
            Some(Recommendation {
                interface: "en1".into(),
                urgent: false
            })
        );
    }

    #[test]
    fn too_few_samples_recommend_nothing() {
        let links = [
            link("en0", true, &[Some(400_000); 30]),
            link("en1", false, &[Some(300_000); 5]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        judge.decide(&links, start);
        assert_eq!(judge.decide(&links, start + SUSTAINED * 2), None);
    }

    #[test]
    fn a_dead_link_is_urgent_even_while_resting() {
        let mut dead = link("en0", true, &[Some(300_000); 30]);
        dead.alive = false;
        let links = [dead, link("en1", false, &[Some(900_000); 30])];
        let mut judge = Judge::default();
        let now = Instant::now();
        judge.rest(now);
        assert_eq!(
            judge.decide(&links, now),
            Some(Recommendation {
                interface: "en1".into(),
                urgent: true
            })
        );
    }

    #[test]
    fn nothing_is_recommended_while_resting_or_without_a_primary() {
        let links = [
            link("en0", true, &[Some(400_000); 30]),
            link("en1", false, &[Some(300_000); 30]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        judge.rest(start);
        judge.decide(&links, start);
        assert_eq!(judge.decide(&links, start + SUSTAINED), None);
        judge.decide(&links, start + REST);
        assert!(judge.decide(&links, start + REST + SUSTAINED).is_some());
        let none = [link("en1", false, &[Some(300_000); 30])];
        assert_eq!(Judge::default().decide(&none, start), None);
    }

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

    #[test]
    fn the_tunnel_that_routes_a_subnet_is_measured() {
        let status = r#"{"Peer":{
            "a":{"Active":true,"CurAddr":"198.51.100.7:41641","PrimaryRoutes":null},
            "b":{"Active":true,"CurAddr":"203.0.113.9:41641","PrimaryRoutes":["192.168.1.0/24"]},
            "c":{"Active":false,"CurAddr":"198.51.100.8:1","PrimaryRoutes":null},
            "d":{"Active":true,"CurAddr":"","Relay":"nyc","PrimaryRoutes":["10.0.0.0/8"]},
            "e":{"Active":true,"CurAddr":"[2001:db8::1]:41641"}}}"#;
        assert_eq!(endpoint(status), Some(Ipv4Addr::new(203, 0, 113, 9)));
        let relayed = r#"{"Peer":{"d":{"Active":true,"CurAddr":"","Relay":"nyc"}}}"#;
        assert_eq!(endpoint(relayed), None);
        assert_eq!(endpoint("{}"), None);
        assert_eq!(endpoint("nonsense"), None);
    }

    /// Needs no network: nothing is sent.
    #[test]
    fn loopback_is_never_a_candidate() {
        assert!(candidates(None).iter().all(|c| c.name != "lo0"));
    }
}
