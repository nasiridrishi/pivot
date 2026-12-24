//! Notices that the link in use carries too little to be of use, though it answers quickly.
//! A line whose data allowance has run out does that.
//!
//! What the computer downloads anyway is watched, which costs nothing. Only when that has
//! been slow for a while is a little downloaded, to tell a slow line from a computer that
//! wants little; and only when the line is slow is the same tried on the others. The numbers
//! below are Pivot's own choices, made to use as little data as will do.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use tracing::info;

use crate::sample::{self, Sample};
use crate::{Candidate, ENOUGH, LinkReport};

/// Bits per second below which a link is slow. A line that its provider holds to 1 Mbit/s was
/// seen to reach almost twice that for a moment.
const SLOW: u64 = 3_000_000;
/// What the computer's own traffic has to reach to show that the link is not slow.
const PROVEN: u64 = 5_000_000;
/// How many times as fast another link has to be to be worth the switch.
const WORTH: u64 = 3;
/// The least it has to carry even then.
const LEAST: u64 = 500_000;

const GLANCE: u32 = 64 * 1024;
/// Before a link is called slow.
const PROOF: u32 = 128 * 1024;
/// Before a link that was slow is trusted again. Some lines let the first of a download
/// through at full speed.
const AMENDS: u32 = 256 * 1024;

/// How many rounds are looked back on, and in how many of them something has to move.
const LOOK_BACK: usize = 15;
const MOST: usize = 10;
/// Bits per second, both ways. Someone waits for something.
const PRESSING: u64 = 64_000;
/// The computer is at least on and used for something.
const TRICKLE: u64 = 8_000;

/// Between two looks. Each that finds nothing wrong doubles it.
const SOONEST: Duration = Duration::from_secs(2 * 60);
const LATEST: Duration = Duration::from_secs(60 * 60);
/// Before a slow link is tried again. Each that finds it slow still doubles it.
const AGAIN: Duration = Duration::from_secs(60 * 60);
const RARELY: Duration = Duration::from_secs(6 * 60 * 60);
/// How long a link that was fast enough counts as that.
const TRUSTED: Duration = Duration::from_secs(60 * 60);
/// How long a switch waits for a look at the other link.
const HELD: Duration = Duration::from_secs(10);

/// Bytes since the interface came up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flow {
    pub received: u64,
    pub sent: u64,
}

struct Mark {
    /// Nothing once the link has made amends. The mark stays, so that a link that is slow
    /// again soon is not tried as often.
    speed: Option<u64>,
    tried: Instant,
    wait: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Check {
    InUse {
        link: String,
        others: Vec<String>,
    },
    Again(String),
    /// Of a link that is about to be used for its better pings.
    Before(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Fine,
    Slow {
        speed: u64,
        others: Vec<(String, u64)>,
    },
    /// It says nothing about the link.
    Unclear,
}

/// Watches the link in use, and remembers which ones were slow.
#[derive(Default)]
pub struct Pace {
    in_use: Option<String>,
    last: Option<(Instant, Flow)>,
    /// The newest last, in bits per second: received, and both ways.
    rates: VecDeque<(u64, u64)>,
    looked: Option<Instant>,
    gap: Option<Duration>,
    marks: HashMap<String, Mark>,
    /// When each link was last known to be fast enough.
    trusted: HashMap<String, Instant>,
    /// The switch that waits for a look, and since when.
    held: Option<(String, Instant)>,
    running: Option<(Check, Receiver<Found>)>,
}

impl Pace {
    /// For each round, with every link that may be used. Marks the slow ones in the reports,
    /// and names a link that is much faster than the one in use.
    pub fn round(
        &mut self,
        links: &[(Candidate, Flow)],
        reports: &mut [LinkReport],
        now: Instant,
    ) -> Option<String> {
        let better = self.finished(now);
        self.watch(links, reports, now);
        let known = |l: &&LinkReport| links.iter().any(|(link, _)| link.name == l.interface);
        let known: Vec<LinkReport> = reports.iter().filter(known).cloned().collect();
        if self.running.is_none()
            && let Some(check) = self.due(&known, now)
        {
            self.start(check, links.iter().map(|(link, _)| link.clone()).collect());
        }
        for report in reports.iter_mut() {
            report.limited_bps = self.limit(&report.interface);
        }
        better.filter(|better| known.iter().any(|l| l.interface == *better && l.alive))
    }

    /// Whether to follow advice that rests on pings alone. If nothing is known of the other
    /// link's speed, the answer is no until a look at it has shown that it is not a slow one.
    pub fn allows(&mut self, to: &str, links: &[(Candidate, Flow)], now: Instant) -> bool {
        // A slow link is advised only if all are.
        let known =
            self.limit(to).is_some() || self.trusted.get(to).is_some_and(|&at| now - at < TRUSTED);
        let since = match &self.held {
            Some((held, since)) if held == to => *since,
            _ => now,
        };
        if known || now - since >= HELD {
            self.held = None;
            return true;
        }
        self.held = Some((to.to_owned(), since));
        if self.running.is_none() {
            let links = links.iter().map(|(link, _)| link.clone()).collect();
            self.start(Check::Before(to.to_owned()), links);
        }
        false
    }

    /// Forgets everything, and stops looking until the next round.
    pub fn stop(&mut self) {
        *self = Self::default();
    }

    fn limit(&self, link: &str) -> Option<u64> {
        self.marks.get(link)?.speed
    }

    fn watch(&mut self, links: &[(Candidate, Flow)], reports: &[LinkReport], now: Instant) {
        let in_use = reports.iter().find(|l| l.primary).map(|l| &l.interface);
        if in_use != self.in_use.as_ref() {
            self.in_use = in_use.cloned();
            self.last = None;
            self.rates.clear();
            self.looked = None;
            self.gap = None;
        }
        let mut all = links.iter();
        let Some((_, flow)) = all.find(|(link, _)| Some(&link.name) == self.in_use.as_ref()) else {
            return;
        };
        let Some((at, last)) = self.last.replace((now, *flow)) else {
            return;
        };
        let seconds = (now - at).as_secs_f64();
        // Counters start over when an interface comes back, and some are short.
        let (Some(received), Some(sent)) = (
            flow.received.checked_sub(last.received),
            flow.sent.checked_sub(last.sent),
        ) else {
            return;
        };
        if seconds <= 0. {
            return;
        }
        let rate = |bytes: u64| (bytes as f64 * 8. / seconds) as u64;
        if self.rates.len() == LOOK_BACK {
            self.rates.pop_front();
        }
        self.rates
            .push_back((rate(received), rate(received + sent)));
        if rate(received) >= PROVEN {
            self.gap = None;
            if let Some(link) = &self.in_use {
                self.trusted.insert(link.clone(), now);
            }
            if let Some(mark) = self.in_use.as_ref().and_then(|l| self.marks.get_mut(l)) {
                mark.speed = None;
            }
        }
    }

    fn due(&self, reports: &[LinkReport], now: Instant) -> Option<Check> {
        let current = reports.iter().find(|l| l.primary && l.alive)?;
        let others = reports.iter().filter(|l| !l.primary && l.alive);
        // With no other link nothing could be done about it.
        others.clone().next()?;
        if self.wants_a_look(now) {
            let mut others: Vec<&LinkReport> = others
                .filter(|l| l.samples >= ENOUGH && self.limit(&l.interface).is_none())
                .collect();
            others.sort_by_key(|l| l.cost_us.unwrap_or(u32::MAX));
            return Some(Check::InUse {
                link: current.interface.clone(),
                others: others.iter().map(|l| l.interface.clone()).collect(),
            });
        }
        let waited = |link: &&LinkReport| {
            let mark = self.marks.get(&link.interface);
            mark.is_some_and(|m| m.speed.is_some() && now - m.tried >= m.wait)
        };
        let again = others.into_iter().find(waited)?;
        Some(Check::Again(again.interface.clone()))
    }

    fn wants_a_look(&self, now: Instant) -> bool {
        if self.rates.iter().any(|&(received, _)| received >= PROVEN) {
            return false;
        }
        let over = |least| self.rates.iter().filter(|(_, both)| *both >= least).count() >= MOST;
        let rested = |gap| self.looked.is_none_or(|at| now - at >= gap);
        over(PRESSING) && rested(self.gap.unwrap_or(SOONEST)) || over(TRICKLE) && rested(LATEST)
    }

    fn start(&mut self, check: Check, links: Vec<Candidate>) {
        let (found, running) = channel();
        let asked = check.clone();
        thread::spawn(move || {
            let Some(server) = sample::server() else {
                let _ = found.send(Found::Unclear);
                return;
            };
            let take = |name: &str, bytes| {
                let link = links.iter().find(|link| link.name == name);
                link.map_or(Sample::Odd, |link| sample::take(link, server, bytes))
            };
            // Nobody listens any more if the check was turned off meanwhile.
            let _ = found.send(perform(&asked, take));
        });
        self.running = Some((check, running));
    }

    fn finished(&mut self, now: Instant) -> Option<String> {
        let (_, running) = self.running.as_ref()?;
        let found = match running.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Found::Unclear,
        };
        let (check, _) = self.running.take()?;
        info!(?check, ?found, "looked at the speed");
        self.learn(check, found, now)
    }

    /// Names the link to switch to, if there is a much faster one.
    fn learn(&mut self, check: Check, found: Found, now: Instant) -> Option<String> {
        let link = match check {
            Check::InUse { link, .. } => {
                // Another one is in use by now, and has a rhythm of its own.
                if self.in_use.as_ref() != Some(&link) {
                    return None;
                }
                self.looked = Some(now);
                let gap = self.gap.unwrap_or(SOONEST);
                self.gap = Some((gap * 2).min(LATEST));
                link
            }
            Check::Again(link) | Check::Before(link) => link,
        };
        let (speed, others) = match found {
            Found::Unclear => {
                if let Some(mark) = self.marks.get_mut(&link) {
                    mark.tried = now;
                }
                // Nothing speaks against it, and it must not be held up for ever.
                self.trusted.insert(link, now);
                return None;
            }
            Found::Fine => {
                self.trusted.insert(link.clone(), now);
                if let Some(mark) = self.marks.get_mut(&link) {
                    mark.speed = None;
                }
                let current = self.in_use.as_ref().filter(|current| **current != link)?;
                let slow = self.limit(current)?;
                return (slow.saturating_mul(WORTH) <= SLOW).then_some(link);
            }
            Found::Slow { speed, others } => (speed, others),
        };
        self.mark(&link, speed, now);
        for (other, speed) in &others {
            if *speed < SLOW {
                self.mark(other, *speed, now);
            } else {
                self.trusted.insert(other.clone(), now);
            }
        }
        others
            .into_iter()
            .filter(|&(_, other)| other >= LEAST && other >= speed.saturating_mul(WORTH))
            .max_by_key(|&(_, other)| other.min(PROVEN))
            .map(|(name, _)| name)
    }

    fn mark(&mut self, link: &str, speed: u64, now: Instant) {
        self.trusted.remove(link);
        let before = self.marks.get(link).map(|mark| mark.wait);
        let wait = before.map_or(AGAIN, |wait| (wait * 2).min(RARELY));
        let mark = Mark {
            speed: Some(speed),
            tried: now,
            wait,
        };
        self.marks.insert(link.to_owned(), mark);
    }
}

/// Without the links that were found slow, unless nothing else works: what answers quickly
/// must not lead back to them.
pub fn without_slow(reports: &[LinkReport]) -> Vec<LinkReport> {
    let works = |l: &&LinkReport| l.alive && l.limited_bps.is_none();
    if !reports.iter().any(|l| works(&l)) {
        return reports.to_vec();
    }
    let kept = |l: &&LinkReport| l.primary || l.limited_bps.is_none();
    reports.iter().filter(kept).cloned().collect()
}

fn perform(check: &Check, take: impl Fn(&str, u32) -> Sample) -> Found {
    let (link, others) = match check {
        Check::InUse { link, others } => (link, others.as_slice()),
        Check::Before(link) => (link, [].as_slice()),
        Check::Again(link) => {
            return match take(link, AMENDS) {
                Sample::Speed(speed) if speed >= SLOW => Found::Fine,
                Sample::Speed(speed) => Found::Slow {
                    speed,
                    others: Vec::new(),
                },
                Sample::Nothing | Sample::Odd => Found::Unclear,
            };
        }
    };
    let mut speed = None;
    for bytes in [GLANCE, PROOF] {
        match take(link, bytes) {
            Sample::Speed(found) if found >= SLOW => return Found::Fine,
            Sample::Speed(found) => speed = speed.max(Some(found)),
            Sample::Nothing => {}
            Sample::Odd => return Found::Unclear,
        }
    }
    let others: Vec<(String, u64)> = others
        .iter()
        .filter_map(|other| match take(other, GLANCE) {
            Sample::Speed(speed) => Some((other.clone(), speed)),
            Sample::Nothing | Sample::Odd => None,
        })
        .collect();
    if speed.is_none() && others.is_empty() {
        // The server may be the one that does not answer.
        return Found::Unclear;
    }
    Found::Slow {
        speed: speed.unwrap_or(0),
        others,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const ROUND: Duration = Duration::from_secs(2);

    fn report(name: &str, primary: bool) -> LinkReport {
        LinkReport {
            interface: name.into(),
            primary,
            alive: true,
            samples: ENOUGH,
            lost: 0,
            median_us: None,
            slow_us: None,
            jitter_us: None,
            cost_us: Some(200_000),
            everyday: None,
            recent_us: None,
            limited_bps: None,
        }
    }

    /// Two lines in made-up time. Each has a speed in bits per second.
    struct World {
        pace: Pace,
        now: Instant,
        in_use: &'static str,
        speeds: HashMap<&'static str, u64>,
        flow: Flow,
        /// Bits per second that the computer would take.
        wants: u64,
        used: u64,
    }

    impl World {
        fn new(cable: u64, wifi: u64, wants: u64) -> Self {
            Self {
                pace: Pace::default(),
                now: Instant::now(),
                in_use: "cable",
                speeds: HashMap::from([("cable", cable), ("wifi", wifi)]),
                flow: Flow::default(),
                wants,
                used: 0,
            }
        }

        fn reports(&self) -> Vec<LinkReport> {
            ["cable", "wifi"]
                .map(|name| {
                    let mut report = report(name, name == self.in_use);
                    report.limited_bps = self.pace.limit(name);
                    report
                })
                .into()
        }

        /// One round, with the look that it leads to, if any. Follows what it says.
        fn round(&mut self) -> bool {
            self.now += ROUND;
            let moved = self.wants.min(self.speeds[self.in_use]) * ROUND.as_secs() / 8;
            self.flow.received += moved;
            let candidate = Candidate {
                name: self.in_use.into(),
                index: 1,
                address: std::net::Ipv4Addr::LOCALHOST,
            };
            let reports = self.reports();
            let links = [(candidate, self.flow)];
            self.pace.watch(&links, &reports, self.now);
            let Some(check) = self.pace.due(&reports, self.now) else {
                return false;
            };
            let used = RefCell::new(0);
            let found = perform(&check, |name, bytes| {
                let speed = self.speeds[name];
                *used.borrow_mut() += u64::from(bytes).min(speed * 3 / 8);
                Sample::Speed(speed)
            });
            self.used += used.into_inner();
            let better = self.pace.learn(check, found, self.now);
            let Some(better) = better else {
                return false;
            };
            self.in_use = ["cable", "wifi"]
                .into_iter()
                .find(|n| **n == better)
                .unwrap();
            true
        }

        fn run(&mut self, time: Duration) -> Option<Duration> {
            let start = self.now;
            while self.now - start < time {
                if self.round() {
                    return Some(self.now - start);
                }
            }
            None
        }
    }

    const MINUTE: Duration = Duration::from_secs(60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn a_line_whose_allowance_ran_out_is_left_within_a_minute() {
        let mut world = World::new(50_000_000, 100_000_000, 20_000_000);
        assert_eq!(world.run(30 * MINUTE), None);
        assert_eq!(world.used, 0);
        world.speeds.insert("cable", 300_000);
        let took = world.run(30 * MINUTE).unwrap();
        assert!(took <= MINUTE, "{took:?}");
        assert_eq!(world.in_use, "wifi");
        assert_eq!(world.pace.limit("cable"), Some(300_000));
    }

    #[test]
    fn a_line_that_barely_moves_is_left_too() {
        let mut world = World::new(20_000, 100_000_000, 20_000_000);
        assert!(world.run(2 * MINUTE).is_some());
    }

    #[test]
    fn it_does_not_go_back_and_forth_when_both_are_slow() {
        let mut world = World::new(300_000, 400_000, 20_000_000);
        assert_eq!(world.run(DAY), None);
        assert!(world.used < 15_000_000, "{}", world.used);
    }

    #[test]
    fn an_idle_computer_uses_nothing_and_a_quiet_one_little() {
        let mut idle = World::new(50_000_000, 50_000_000, 2_000);
        assert_eq!(idle.run(DAY), None);
        assert_eq!(idle.used, 0);
        let mut quiet = World::new(50_000_000, 50_000_000, 20_000);
        assert_eq!(quiet.run(DAY), None);
        assert!(quiet.used < 2_000_000, "{}", quiet.used);
        let mut music = World::new(50_000_000, 50_000_000, 320_000);
        assert_eq!(music.run(DAY), None);
        assert!(music.used < 2_500_000, "{}", music.used);
    }

    #[test]
    fn a_slow_line_is_trusted_again_when_it_has_recovered() {
        let mut world = World::new(300_000, 100_000_000, 20_000_000);
        assert!(world.run(5 * MINUTE).is_some());
        assert!(world.run(DAY).is_none());
        assert!(world.pace.limit("cable").is_some());
        world.speeds.insert("cable", 50_000_000);
        assert!(world.run(DAY).is_none());
        assert_eq!(world.pace.limit("cable"), None);
    }

    #[test]
    fn a_slow_line_is_better_than_one_that_hardly_moves() {
        let mut world = World::new(100_000, 1_200_000, 20_000_000);
        assert!(world.run(2 * MINUTE).is_some());
        assert_eq!(world.run(DAY), None);
    }

    #[test]
    fn the_first_of_two_slow_lines_to_recover_is_used() {
        let mut world = World::new(300_000, 400_000, 20_000_000);
        assert_eq!(world.run(30 * MINUTE), None);
        world.speeds.insert("wifi", 50_000_000);
        assert!(world.run(7 * 60 * MINUTE).is_some());
        assert_eq!(world.in_use, "wifi");
    }

    #[test]
    fn better_pings_do_not_lead_to_a_link_that_turns_out_slow() {
        let mut pace = Pace::default();
        let start = Instant::now();
        // As if a look were under way, so that none goes out to the network.
        let look = |pace: &mut Pace| {
            let (found, running) = channel();
            pace.running = Some((Check::Before("cable".into()), running));
            found
        };
        let found = look(&mut pace);
        assert!(!pace.allows("cable", &[], start));
        let slow = Found::Slow {
            speed: 300_000,
            others: Vec::new(),
        };
        found.send(slow).unwrap();
        assert_eq!(pace.finished(start + ROUND), None);
        assert_eq!(pace.limit("cable"), Some(300_000));

        let mut pace = Pace::default();
        let found = look(&mut pace);
        assert!(!pace.allows("cable", &[], start));
        found.send(Found::Fine).unwrap();
        pace.finished(start + ROUND);
        assert!(pace.allows("cable", &[], start + ROUND));
        let _found = look(&mut pace);
        assert!(!pace.allows("cable", &[], start + 2 * TRUSTED));
        assert!(pace.allows("cable", &[], start + 2 * TRUSTED + HELD));
    }

    #[test]
    fn quick_answers_do_not_lead_back_to_a_slow_link() {
        let mut slow = report("cable", false);
        slow.limited_bps = Some(300_000);
        let mut in_use = report("wifi", true);
        let names = |reports: &[LinkReport]| -> Vec<String> {
            let kept = without_slow(reports);
            kept.into_iter().map(|l| l.interface).collect()
        };
        assert_eq!(names(&[slow.clone(), in_use.clone()]), ["wifi"]);
        in_use.alive = false;
        assert_eq!(names(&[slow, in_use]), ["cable", "wifi"]);
    }

    #[test]
    fn a_server_that_does_not_answer_says_nothing_of_the_link() {
        let check = Check::InUse {
            link: "cable".into(),
            others: vec!["wifi".into()],
        };
        assert_eq!(perform(&check, |_, _| Sample::Nothing), Found::Unclear);
        assert_eq!(perform(&check, |_, _| Sample::Odd), Found::Unclear);
        let only_wifi = |name: &str, _| match name {
            "wifi" => Sample::Speed(9_000_000),
            _ => Sample::Nothing,
        };
        let found = Found::Slow {
            speed: 0,
            others: vec![("wifi".into(), 9_000_000)],
        };
        assert_eq!(perform(&check, only_wifi), found);
    }
}
