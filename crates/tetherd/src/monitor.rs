//! Watches every connection the Mac could use for the internet, and says when another one
//! would serve better than the one in use.
//!
//! Each link is measured with echo requests that leave through that link only, so nothing
//! has to be switched to compare them. They go to a server that is near wherever the Mac is,
//! and to a few that are far: a link can be good to the first and poor to the rest. The targets, the intervals, the
//! window, the weights and the margins below are this program's own choices, not taken from
//! any specification.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::CStr;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, PoisonError};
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
/// The newest samples kept of each target. A target has its turn every two to six seconds,
/// so this spans one to three minutes.
const WINDOW: usize = 30;
/// Fewer samples than this, over all targets, say too little to compare links.
const ENOUGH: u32 = 15;
/// A link is compared only once it has this many samples of every target.
const FEW: u32 = 5;
/// A link that answers nothing for this many rounds is dead.
const DEAD_AFTER: u32 = 3;
/// Another link has to be better by this much, and by this share of the current cost.
const MARGIN_US: u32 = 30_000;
const MARGIN_PERCENT: u32 = 15;
/// What one percent of lost replies adds to a link's cost.
const LOSS_COST_US: u32 = 25_000;
/// How long another link has to stay better by just the margin before it is recommended. One
/// that is better by more margins than one gets there as many times sooner.
const SUSTAINED: Duration = Duration::from_secs(60);
/// The most that a large lead shortens the wait by.
const FASTEST: f64 = 6.0;
/// The newest replies, over all targets, that tell how a link does right now. Two come each
/// round, so this spans 18 seconds.
const RECENT: usize = 18;
/// Another link has to be better by this much over the newest replies to shorten the wait.
/// One lost reply in `RECENT` costs less, so chance alone seldom does.
const RECENT_MARGIN_US: u32 = 150_000;
/// For this long after a switch, only a link that is better by `CLEAR` margins right now is
/// recommended.
const REST: Duration = Duration::from_secs(300);
const CLEAR: f64 = 3.0;
/// Public resolvers that answer echo requests from somewhere near, wherever the Mac is. The
/// first is the near target. The second tells a dead link from a dead target.
const ANCHORS: [Ipv4Addr; 2] = [Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(1, 1, 1, 1)];
/// Hosts that one operator, Vultr, publishes for measuring the delay to its regions. They
/// answer echo requests, and unlike the resolvers each is in one place. If they go away,
/// the links are compared on the other targets alone.
const FAR: [(&str, &str); 3] = [
    ("US east", "nj-us-ping.vultr.com"),
    ("US west", "lax-ca-us-ping.vultr.com"),
    ("Europe", "fra-de-ping.vultr.com"),
];
const NAMES_EVERY: Duration = Duration::from_secs(30);
/// How long a looked-up address is used before it is looked up again.
const NAME_LIFE: Duration = Duration::from_secs(3600);
/// The cost of a target that a link cannot reach while another link can: every reply late
/// and every one lost.
const UNREACHED_US: u32 = 1_000_000 + 100 * LOSS_COST_US;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    Near,
    Far,
}

impl TargetKind {
    /// How much a target counts in a link's cost. The near one counts least: nearly every link
    /// is good to a server nearby.
    fn weight(self) -> u32 {
        match self {
            Self::Far => 2,
            Self::Near => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub kind: TargetKind,
    #[serde(default)]
    pub name: String,
    pub address: String,
}

/// A target with its address looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Aim {
    kind: TargetKind,
    name: String,
    address: Ipv4Addr,
}

impl From<&Aim> for Target {
    fn from(aim: &Aim) -> Self {
        Self {
            kind: aim.kind,
            name: aim.name.clone(),
            address: aim.address.to_string(),
        }
    }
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
    #[serde(default)]
    pub everyday: Option<Everyday>,
    /// Like the cost, over the newest replies alone.
    #[serde(skip)]
    pub recent_us: Option<u32>,
}

/// How a link does for what most people use the internet for. The user's own target is left
/// out: it may answer on one link only, which says nothing about the rest of the internet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Everyday {
    /// The times are to the near target, as the servers of games, calls and films are mostly
    /// near.
    pub typical_us: u32,
    pub slow_us: u32,
    pub jitter_us: u32,
    /// Over the near and the far targets, because one target alone has too few samples to
    /// tell one percent of loss from three.
    pub samples: u32,
    pub lost: u32,
}

impl Everyday {
    fn new(near: &LinkReport, far: &[&LinkReport]) -> Option<Self> {
        if near.samples < FEW {
            return None;
        }
        let all = || far.iter().copied().chain([near]);
        Some(Self {
            typical_us: near.median_us?,
            slow_us: near.slow_us?,
            jitter_us: near.jitter_us?,
            samples: all().map(|part| part.samples).sum(),
            lost: all().map(|part| part.lost).sum(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recommendation {
    pub interface: String,
    /// The link in use has stopped answering.
    pub urgent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The target that counts most.
    pub target: Target,
    /// Every target that some link reaches.
    #[serde(default)]
    pub targets: Vec<Target>,
    pub links: Vec<LinkReport>,
    pub recommendation: Option<Recommendation>,
    /// The built-in interface that the helper has put first.
    pub preferred: Option<String>,
    pub preference_error: Option<String>,
}

/// The replies of one link from one target, newest last. `None` is a lost one.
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
            everyday: None,
            recent_us: None,
        }
    }
}

impl Samples {
    fn answered(&self) -> bool {
        self.0.iter().any(Option::is_some)
    }
}

/// One link's reports for each target, as one report. `parts` holds the weight and the report
/// for every target that some link reaches, so that all links are judged on the same ones.
fn combine(interface: &str, primary: bool, alive: bool, parts: &[(u32, LinkReport)]) -> LinkReport {
    let weighted = |value: &dyn Fn(&LinkReport) -> Option<u32>| {
        let (sum, weights) = parts
            .iter()
            .filter_map(|(weight, part)| Some((u64::from(*weight), u64::from(value(part)?))))
            .fold((0, 0), |(sum, weights), (weight, value)| {
                (sum + weight * value, weights + weight)
            });
        (weights > 0).then(|| (sum / weights) as u32)
    };
    let known = !parts.is_empty() && parts.iter().all(|(_, part)| part.samples >= FEW);
    LinkReport {
        interface: interface.to_owned(),
        primary,
        alive,
        samples: parts.iter().map(|(_, part)| part.samples).sum(),
        lost: parts.iter().map(|(_, part)| part.lost).sum(),
        median_us: weighted(&|part| part.median_us),
        slow_us: weighted(&|part| part.slow_us),
        jitter_us: weighted(&|part| part.jitter_us),
        cost_us: known
            .then(|| weighted(&|part| Some(part.cost_us.unwrap_or(UNREACHED_US))))
            .flatten(),
        everyday: None,
        recent_us: None,
    }
}

/// Addresses of host names, looked up apart from the rounds: a lookup takes as long as the
/// resolver likes, and a round must not wait for it.
#[derive(Default)]
struct Names(Mutex<HashMap<String, (Ipv4Addr, Instant)>>);

impl Names {
    fn get(&self, host: &str) -> Option<Ipv4Addr> {
        if let Ok(address) = host.parse() {
            return Some(address);
        }
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        names.get(host).map(|&(address, _)| address)
    }

    /// An address that can no longer be looked up stays in use.
    fn refresh(&self, host: &str) {
        let fresh = {
            let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            names
                .get(host)
                .is_some_and(|(_, at)| at.elapsed() < NAME_LIFE)
        };
        if fresh || host.parse::<Ipv4Addr>().is_ok() {
            return;
        }
        let found = (host, 0).to_socket_addrs().ok().and_then(|mut all| {
            all.find_map(|address| match address {
                SocketAddr::V4(v4) => Some(*v4.ip()),
                SocketAddr::V6(_) => None,
            })
        });
        match found {
            Some(address) => {
                debug!(host, %address, "looked up");
                let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                names.insert(host.to_owned(), (address, Instant::now()));
            }
            None => debug!(host, "could not be looked up"),
        }
    }

    fn keep_fresh(self: &Arc<Self>, shared: &Arc<Shared>) {
        let (names, shared) = (self.clone(), shared.clone());
        thread::spawn(move || {
            while !shared.quitting() {
                for (_, host) in FAR {
                    names.refresh(host);
                }
                thread::sleep(NAMES_EVERY);
            }
        });
    }
}

/// What to measure against: the near target, and each far one whose address is known.
fn aims(names: &Names) -> Vec<Aim> {
    let mut aims = vec![near()];
    for (name, host) in FAR {
        if let Some(address) = names.get(host) {
            aims.push(Aim {
                kind: TargetKind::Far,
                name: name.into(),
                address,
            });
        }
    }
    let mut seen = HashSet::new();
    aims.retain(|aim| seen.insert(aim.address));
    aims
}

/// The targets whose turn it is in a round: one of the far ones, and one of the others.
fn turn(aims: &[Aim], round: u16) -> Vec<Ipv4Addr> {
    let (far, others): (Vec<&Aim>, Vec<&Aim>) =
        aims.iter().partition(|aim| aim.kind == TargetKind::Far);
    [others, far]
        .iter()
        .filter(|group| !group.is_empty())
        .map(|group| group[usize::from(round) % group.len()].address)
        .collect()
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

/// Remembers how far and for how long the link in use has been beaten, so that a brief lead
/// recommends nothing and a large one does so soon. Which link is ahead may change meanwhile:
/// two better links that trade places are still both better.
#[derive(Default)]
struct Judge {
    /// Seconds of being better by one margin. A lead of two margins counts double, and time
    /// without a lead is taken off again, so that a link in use that fails in bursts is left
    /// too.
    beaten: f64,
    decided: Option<Instant>,
    resting_until: Option<Instant>,
}

impl Judge {
    fn rest(&mut self, now: Instant) {
        self.beaten = 0.0;
        self.resting_until = Some(now + REST);
    }

    fn decide(&mut self, links: &[LinkReport], now: Instant) -> Option<Recommendation> {
        let since = self.decided.replace(now);
        // A round that was held up says nothing about the time it took.
        let passed = since.map_or(Duration::ZERO, |at| (now - at).min(INTERVAL * 2));
        let current = links.iter().find(|l| l.primary)?;
        let best = links
            .iter()
            .filter(|l| !l.primary && l.alive && l.samples >= ENOUGH)
            .filter_map(|l| Some((l, l.cost_us?.max(l.recent_us.unwrap_or(0)))))
            .min_by_key(|&(_, cost)| cost)
            .map(|(best, _)| best);
        let Some(best) = best else {
            self.beaten = 0.0;
            return None;
        };
        if !current.alive {
            self.beaten = 0.0;
            return Some(Recommendation {
                interface: best.interface.clone(),
                urgent: true,
            });
        }
        let lead = if current.samples >= ENOUGH {
            lead(current, best)
        } else {
            0.0
        };
        let resting = self.resting_until.is_some_and(|until| now < until);
        let needed = if resting { CLEAR } else { 1.0 };
        if lead < needed {
            self.beaten = (self.beaten - passed.as_secs_f64()).max(0.0);
            return None;
        }
        let enough = SUSTAINED.as_secs_f64();
        self.beaten = (self.beaten + passed.as_secs_f64() * lead).min(enough);
        (self.beaten >= enough).then(|| Recommendation {
            interface: best.interface.clone(),
            urgent: false,
        })
    }
}

/// By how many margins `other` is better than the link in use. More than one only if the
/// newest replies agree: the older ones may tell of trouble that is over.
fn lead(current: &LinkReport, other: &LinkReport) -> f64 {
    let margins = |current: Option<u32>, other: Option<u32>, least: u32| {
        let (Some(current), Some(other)) = (current, other) else {
            return 0.0;
        };
        let margin = least.max(current / 100 * MARGIN_PERCENT);
        (f64::from(current) - f64::from(other)) / f64::from(margin)
    };
    let whole = margins(current.cost_us, other.cost_us, MARGIN_US);
    let recent = margins(current.recent_us, other.recent_us, RECENT_MARGIN_US);
    if recent > 1.0 {
        whole.max(recent).min(FASTEST)
    } else {
        whole.min(1.0)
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
    history: History,
}

/// What one link has answered.
#[derive(Default)]
struct History {
    /// By target.
    samples: HashMap<Ipv4Addr, Samples>,
    /// The newest replies of all targets, newest last.
    recent: VecDeque<(Ipv4Addr, Option<u32>)>,
    /// Rounds in a row without any reply.
    quiet: u32,
}

impl History {
    /// Takes in one round: the reply of each target whose turn it was, and whether anything
    /// was heard at all.
    fn record(&mut self, replies: &[(Ipv4Addr, Option<u32>)], heard: bool) {
        for &(target, reply) in replies {
            self.samples.entry(target).or_default().push(reply);
            if self.recent.len() == RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back((target, reply));
        }
        self.quiet = if heard { 0 } else { self.quiet + 1 };
    }

    /// The typical delay plus what the losses cost. The losses are counted over all targets
    /// together, because each one has only a few replies here.
    fn recent_us(&self, reached: &[&Aim]) -> Option<u32> {
        let (mut sum, mut weights, mut asked, mut lost) = (0, 0, 0, 0);
        for aim in reached {
            let of_target = self.recent.iter().filter(|(to, _)| *to == aim.address);
            let mut times: Vec<u32> = Vec::new();
            for (_, reply) in of_target {
                asked += 1;
                match reply {
                    Some(time) => times.push(*time),
                    None => lost += 1,
                }
            }
            times.sort_unstable();
            if let Some(typical) = rank(&times, 50) {
                sum += u64::from(aim.kind.weight()) * u64::from(typical);
                weights += u64::from(aim.kind.weight());
            }
        }
        if asked < RECENT as u32 / 2 {
            return None;
        }
        let typical = sum.checked_div(weights).unwrap_or(0) as u32;
        Some(typical + lost * 100 / asked * LOSS_COST_US)
    }

    fn report(&self, interface: &str, primary: bool, reached: &[&Aim]) -> LinkReport {
        let none = Samples::default();
        let alive = self.quiet < DEAD_AFTER;
        let parts: Vec<(u32, LinkReport)> = reached
            .iter()
            .map(|aim| {
                let samples = self.samples.get(&aim.address).unwrap_or(&none);
                (aim.kind.weight(), samples.report(interface, primary, alive))
            })
            .collect();
        let of = |kind: TargetKind| -> Vec<&LinkReport> {
            let pairs = reached.iter().zip(&parts);
            pairs
                .filter(|(aim, _)| aim.kind == kind)
                .map(|(_, (_, part))| part)
                .collect()
        };
        let near = of(TargetKind::Near);
        let far = of(TargetKind::Far);
        LinkReport {
            everyday: near.first().and_then(|near| Everyday::new(near, &far)),
            recent_us: self.recent_us(reached),
            ..combine(interface, primary, alive, &parts)
        }
    }
}

/// The targets that some link reaches. One that no link reaches says nothing about the links.
fn reached<'a>(aims: &'a [Aim], histories: &[&History]) -> Vec<&'a Aim> {
    let answered = |aim: &&Aim| {
        histories
            .iter()
            .any(|h| h.samples.get(&aim.address).is_some_and(Samples::answered))
    };
    aims.iter().filter(answered).collect()
}

/// Runs until the supervisor is told to quit.
pub fn run(shared: &Arc<Shared>, helper: &helper::Shared) {
    let mut links: HashMap<String, Link> = HashMap::new();
    let mut judge = Judge::default();
    let mut round: u16 = 0;
    let names = Arc::new(Names::default());
    names.keep_fresh(shared);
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
        let aims = aims(&names);
        for link in links.values_mut() {
            link.history
                .samples
                .retain(|address, _| aims.iter().any(|aim| aim.address == *address));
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
            let cost = |wanted: &dyn Fn(&LinkReport) -> bool| {
                let found = reports.iter().find(|l| wanted(l));
                found.map(|l| (l.cost_us, l.recent_us))
            };
            info!(
                interface = advice.interface,
                urgent = advice.urgent,
                from = ?cost(&|l| l.primary),
                to = ?cost(&|l| l.interface == advice.interface),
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

fn near() -> Aim {
    Aim {
        kind: TargetKind::Near,
        name: "Nearby".into(),
        address: ANCHORS[0],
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
        if link.history.quiet > 0 && !targets.contains(&anchor) {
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

#[cfg(test)]
mod simulation;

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

    /// Decides once a round from `from` to `to` seconds after the start, and gives the last
    /// decision.
    fn decide_through(
        judge: &mut Judge,
        links: &[LinkReport],
        start: Instant,
        (from, to): (u64, u64),
    ) -> Option<Recommendation> {
        (from..=to)
            .step_by(INTERVAL.as_secs() as usize)
            .map(|second| judge.decide(links, start + Duration::from_secs(second)))
            .last()
            .flatten()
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
        let found = decide_through(&mut judge, &[steady, spiky], Instant::now(), (0, 120));
        assert_eq!(found, None);
    }

    #[test]
    fn a_better_link_is_recommended_only_after_it_has_stayed_better() {
        let links = [
            link("en0", true, &[Some(400_000); 30]),
            link("en1", false, &[Some(300_000); 30]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        assert_eq!(decide_through(&mut judge, &links, start, (0, 58)), None);
        assert_eq!(
            decide_through(&mut judge, &links, start, (60, 60)),
            Some(Recommendation {
                interface: "en1".into(),
                urgent: false
            })
        );
        let close = [
            link("en0", true, &[Some(310_000); 30]),
            link("en1", false, &[Some(300_000); 30]),
        ];
        assert_eq!(decide_through(&mut judge, &close, start, (62, 62)), None);
    }

    #[test]
    fn the_newest_replies_have_to_agree_before_a_lead_counts_for_more() {
        let with = |recent_us, primary, delay| LinkReport {
            recent_us: Some(recent_us),
            ..link("en0", primary, &[Some(delay); 30])
        };
        let other = with(300_000, false, 300_000);
        assert_eq!(lead(&with(300_000, true, 900_000), &other), 1.0);
        assert!(lead(&with(900_000, true, 900_000), &other) > CLEAR);
        assert_eq!(lead(&with(5_000_000, true, 300_000), &other), FASTEST);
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
        assert_eq!(
            decide_through(&mut judge, &wifi_ahead, start, (0, 30)),
            None
        );
        assert_eq!(
            decide_through(&mut judge, &phone_ahead, start, (32, 58)),
            None
        );
        assert_eq!(
            decide_through(&mut judge, &wifi_ahead, start, (60, 60)),
            Some(Recommendation {
                interface: "en1".into(),
                urgent: false
            })
        );
    }

    #[test]
    fn targets_are_weighed_and_a_link_needs_samples_of_each() {
        let part = |values: &[Option<u32>]| link("en0", true, values);
        let both = [
            (TargetKind::Near.weight(), part(&[Some(40_000); 10])),
            (TargetKind::Far.weight(), part(&[Some(340_000); 10])),
        ];
        let r = combine("en0", true, true, &both);
        assert_eq!((r.samples, r.lost), (20, 0));
        assert_eq!(r.slow_us, Some(240_000));
        assert_eq!(r.cost_us, Some(240_000));
        let thin = [both[0].clone(), (2, part(&[Some(340_000); 3]))];
        assert_eq!(combine("en0", true, true, &thin).cost_us, None);
        let cut_off = [both[0].clone(), (2, part(&[None; 10]))];
        let r = combine("en0", true, true, &cut_off);
        assert_eq!(r.cost_us, Some((40_000 + 2 * UNREACHED_US) / 3));
        assert_eq!(r.slow_us, Some(40_000));
        assert_eq!(combine("en0", true, true, &[]).cost_us, None);
    }

    #[test]
    fn everyday_use_takes_delay_from_near_and_loss_from_near_and_far() {
        let part = |values: &[Option<u32>]| link("en1", false, values);
        let near = part(&[Some(40_000); 10]);
        let mut spotty = [Some(300_000); 10];
        spotty[4] = None;
        let far = part(&spotty);
        assert_eq!(
            Everyday::new(&near, &[&far]),
            Some(Everyday {
                typical_us: 40_000,
                slow_us: 40_000,
                jitter_us: 0,
                samples: 20,
                lost: 1,
            })
        );
        assert_eq!(Everyday::new(&part(&[Some(40_000); 3]), &[&far]), None);
        assert_eq!(Everyday::new(&part(&[None; 10]), &[&far]), None);
    }

    /// `readsWhatTetherdReports` in the app reads the same text.
    #[test]
    fn reports_have_this_form() {
        let report = LinkReport {
            interface: "en1".into(),
            primary: false,
            alive: true,
            samples: 10,
            lost: 0,
            median_us: Some(1),
            slow_us: Some(2),
            jitter_us: Some(3),
            cost_us: Some(4),
            everyday: Some(Everyday {
                typical_us: 5,
                slow_us: 6,
                jitter_us: 7,
                samples: 8,
                lost: 9,
            }),
            recent_us: Some(10),
        };
        assert_eq!(
            serde_json::to_string(&report).unwrap(),
            concat!(
                r#"{"interface":"en1","primary":false,"alive":true,"samples":10,"lost":0,"#,
                r#""median_us":1,"slow_us":2,"jitter_us":3,"cost_us":4,"#,
                r#""everyday":{"typical_us":5,"slow_us":6,"jitter_us":7,"samples":8,"lost":9}}"#
            )
        );
    }

    #[test]
    fn each_round_has_a_far_target_and_another() {
        let names = Names::default();
        assert_eq!(aims(&names), [near()]);
        let far = |last| Aim {
            kind: TargetKind::Far,
            name: String::new(),
            address: Ipv4Addr::new(198, 51, 100, last),
        };
        let all = [aims(&names), vec![far(1), far(2), far(3)]].concat();
        assert_eq!(turn(&all, 0), [ANCHORS[0], far(1).address]);
        assert_eq!(turn(&all, 1), [ANCHORS[0], far(2).address]);
        assert_eq!(turn(&all, 2), [ANCHORS[0], far(3).address]);
        assert_eq!(turn(&[near()], 7), [ANCHORS[0]]);
    }

    #[test]
    fn too_few_samples_recommend_nothing() {
        let links = [
            link("en0", true, &[Some(400_000); 30]),
            link("en1", false, &[Some(300_000); 5]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        assert_eq!(decide_through(&mut judge, &links, start, (0, 120)), None);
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
    fn a_small_lead_waits_for_the_rest_to_end_and_nothing_happens_without_a_primary() {
        let links = [
            link("en0", true, &[Some(400_000); 30]),
            link("en1", false, &[Some(300_000); 30]),
        ];
        let mut judge = Judge::default();
        let start = Instant::now();
        judge.rest(start);
        assert_eq!(decide_through(&mut judge, &links, start, (0, 298)), None);
        assert_eq!(decide_through(&mut judge, &links, start, (300, 356)), None);
        assert!(decide_through(&mut judge, &links, start, (358, 360)).is_some());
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

    /// Needs no network: nothing is sent.
    #[test]
    fn loopback_is_never_a_candidate() {
        assert!(candidates(None).iter().all(|c| c.name != "lo0"));
    }
}
