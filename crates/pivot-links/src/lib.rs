//! Compares connections and says when another one would serve better than the one in use.
//! What sends the echo requests and what changes the routing is up to each system's program.
//!
//! A link can be good to a server nearby and poor to the rest, so it is measured against one
//! that is near wherever the computer is, and against a few that are far. The targets, the
//! intervals, the window, the weights and the margins below are this program's own choices,
//! not taken from any specification.

mod pace;
mod sample;

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tracing::debug;

pub use pace::{Flow, Pace, without_slow};

pub const INTERVAL: Duration = Duration::from_secs(2);
/// A reply that takes longer counts as lost.
pub const REPLY_WAIT: Duration = Duration::from_secs(1);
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
/// Public resolvers that answer echo requests from somewhere near, wherever the computer is. The
/// first is the near target. The second tells a dead link from a dead target.
pub const ANCHORS: [Ipv4Addr; 2] = [Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(1, 1, 1, 1)];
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
    pub fn weight(self) -> u32 {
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
pub struct Aim {
    pub kind: TargetKind,
    pub name: String,
    pub address: Ipv4Addr,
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
    /// Whether the system sends default traffic through it.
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
    /// Bits per second, if the link was found to carry too little to be of use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limited_bps: Option<u64>,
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

impl Recommendation {
    /// To a link that carries much more than the one in use.
    pub fn faster(interface: String) -> Self {
        Self {
            interface,
            urgent: false,
        }
    }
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
            limited_bps: None,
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
        limited_bps: None,
    }
}

/// Addresses of host names, looked up apart from the rounds: a lookup takes as long as the
/// resolver likes, and a round must not wait for it.
#[derive(Default)]
pub struct Names(Mutex<HashMap<String, (Ipv4Addr, Instant)>>);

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

    /// Keeps looking the far targets up until `quitting` says so.
    pub fn keep_fresh(self: &Arc<Self>, quitting: impl Fn() -> bool + Send + 'static) {
        let names = self.clone();
        thread::spawn(move || {
            while !quitting() {
                for (_, host) in FAR {
                    names.refresh(host);
                }
                thread::sleep(NAMES_EVERY);
            }
        });
    }
}

/// What to measure against: the near target, and each far one whose address is known.
pub fn aims(names: &Names) -> Vec<Aim> {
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
pub fn turn(aims: &[Aim], round: u16) -> Vec<Ipv4Addr> {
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
pub struct Judge {
    /// Seconds of being better by one margin. A lead of two margins counts double, and time
    /// without a lead is taken off again, so that a link in use that fails in bursts is left
    /// too.
    beaten: f64,
    decided: Option<Instant>,
    resting_until: Option<Instant>,
}

impl Judge {
    /// Ends the rest: whoever asks for the best link wants it now.
    pub fn wake(&mut self) {
        self.resting_until = None;
    }

    pub fn rest(&mut self, now: Instant) {
        self.beaten = 0.0;
        self.resting_until = Some(now + REST);
    }

    pub fn decide(&mut self, links: &[LinkReport], now: Instant) -> Option<Recommendation> {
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
pub struct Candidate {
    pub name: String,
    pub index: u32,
    pub address: Ipv4Addr,
}

/// What one link has answered.
#[derive(Default)]
pub struct History {
    /// By target.
    samples: HashMap<Ipv4Addr, Samples>,
    /// The newest replies of all targets, newest last.
    recent: VecDeque<(Ipv4Addr, Option<u32>)>,
    /// Rounds in a row without any reply.
    quiet: u32,
}

impl History {
    /// Forgets the targets that are no longer measured.
    pub fn keep_only(&mut self, aims: &[Aim]) {
        self.samples
            .retain(|address, _| aims.iter().any(|aim| aim.address == *address));
    }

    /// Whether the link answered nothing in the last round, so that it is worth asking one
    /// more host.
    pub fn is_quiet(&self) -> bool {
        self.quiet > 0
    }

    /// Takes in one round: the reply of each target whose turn it was, and whether anything
    /// was heard at all.
    pub fn record(&mut self, replies: &[(Ipv4Addr, Option<u32>)], heard: bool) {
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

    pub fn report(&self, interface: &str, primary: bool, reached: &[&Aim]) -> LinkReport {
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
            limited_bps: None,
            ..combine(interface, primary, alive, &parts)
        }
    }
}

/// The targets that some link reaches. One that no link reaches says nothing about the links.
pub fn reached<'a>(aims: &'a [Aim], histories: &[&History]) -> Vec<&'a Aim> {
    let answered = |aim: &&Aim| {
        histories
            .iter()
            .any(|h| h.samples.get(&aim.address).is_some_and(Samples::answered))
    };
    aims.iter().filter(answered).collect()
}

pub fn near() -> Aim {
    Aim {
        kind: TargetKind::Near,
        name: "Nearby".into(),
        address: ANCHORS[0],
    }
}

/// The candidate that the system routes default traffic through. Connecting a UDP socket sends
/// nothing; it only makes the kernel choose a route and a source address.
pub fn primary(candidates: &[Candidate]) -> Option<String> {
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
            limited_bps: None,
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
}
