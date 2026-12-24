//! Runs the measuring and the choosing on connections that go bad in known ways, in made-up
//! time and without a network.

use super::*;

/// The same numbers on every run (Marsaglia, "Xorshift RNGs", 2003).
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// How a connection does at one moment.
#[derive(Clone, Copy)]
struct State {
    /// Share of requests that get no reply.
    loss: f64,
    /// Added to the delay to every target.
    extra_ms: f64,
    /// The most that chance adds on top.
    noise_ms: f64,
}

const GOOD: State = State {
    loss: 0.0,
    extra_ms: 0.0,
    noise_ms: 12.0,
};
const DEAD: State = lossy(1.0);

const fn lossy(loss: f64) -> State {
    State { loss, ..GOOD }
}

const fn slow(extra_ms: f64, noise_ms: f64) -> State {
    State {
        extra_ms,
        noise_ms,
        ..GOOD
    }
}

type Course<'a> = &'a dyn Fn(u64) -> State;

/// Every switch in the given time, as the second it came at and the connection it went to.
/// `en0` is in use at the start.
fn switches(seed: u64, seconds: u64, courses: &[(&str, Course)]) -> Vec<(u64, String)> {
    let far = |last: u8| Aim {
        kind: TargetKind::Far,
        name: String::new(),
        address: Ipv4Addr::new(198, 51, 100, last),
    };
    let aims = [near(), far(1), far(2), far(3)];
    let base_ms = |target: Ipv4Addr| match target.octets() {
        [198, 51, 100, 1] => 230.0,
        [198, 51, 100, 2] => 270.0,
        [198, 51, 100, 3] => 150.0,
        _ => 40.0,
    };
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut histories: Vec<History> = courses.iter().map(|_| History::default()).collect();
    let mut judge = Judge::default();
    let mut in_use = "en0".to_owned();
    let mut found = Vec::new();
    let start = Instant::now();
    for round in 1..=seconds / INTERVAL.as_secs() {
        let second = round * INTERVAL.as_secs();
        let now = start + Duration::from_secs(second);
        for ((_, course), history) in courses.iter().zip(&mut histories) {
            let state = course(second);
            let mut ask = |target| {
                let ms = base_ms(target) + state.extra_ms + dice.roll() * state.noise_ms;
                let answered = dice.roll() >= state.loss && ms < REPLY_WAIT.as_millis() as f64;
                answered.then_some((ms * 1000.0) as u32)
            };
            let replies: Vec<_> = turn(&aims, round as u16)
                .into_iter()
                .map(|target| (target, ask(target)))
                .collect();
            let anchor = history.quiet > 0 && ask(ANCHORS[1]).is_some();
            let heard = anchor || replies.iter().any(|(_, reply)| reply.is_some());
            history.record(&replies, heard);
        }
        let reached = reached(&aims, &histories.iter().collect::<Vec<_>>());
        let reports: Vec<LinkReport> = courses
            .iter()
            .zip(&histories)
            .map(|((name, _), history)| history.report(name, *name == in_use, &reached))
            .collect();
        if let Some(advice) = judge.decide(&reports, now) {
            judge.rest(now);
            in_use.clone_from(&advice.interface);
            found.push((second, advice.interface));
        }
    }
    found
}

const RUNS: u64 = 10;
/// When a connection goes bad: late enough for every window to be full.
const BAD_AT: u64 = 300;

/// How long `en0` stays in use after it goes bad while `en1` stays good, at worst.
fn slowest(course: Course) -> u64 {
    (1..=RUNS)
        .map(|seed| {
            let found = switches(seed, BAD_AT + 300, &[("en0", course), ("en1", &|_| GOOD)]);
            assert_eq!(found.len(), 1, "run {seed}: {found:?}");
            assert!(found[0].0 > BAD_AT, "run {seed}: {found:?}");
            found[0].0 - BAD_AT
        })
        .max()
        .unwrap()
}

fn hourly(en0: Course, en1: Course) -> f64 {
    let all = (1..=RUNS).map(|seed| switches(seed, 3600, &[("en0", en0), ("en1", en1)]).len());
    all.sum::<usize>() as f64 / RUNS as f64
}

#[test]
fn the_worse_a_connection_gets_the_sooner_it_is_left() {
    for (name, state, within) in [
        ("no reply at all", DEAD, 6),
        ("half lost", lossy(0.5), 30),
        ("a third lost", lossy(0.33), 40),
        ("300 ms slower", slow(300.0, 80.0), 30),
        ("160 ms slower and unsteady", slow(120.0, 160.0), 40),
        ("80 ms slower", slow(80.0, 20.0), 80),
    ] {
        let took = slowest(&|t| if t > BAD_AT { state } else { GOOD });
        assert!(took <= within, "{name}: {took} s");
    }
}

#[test]
fn a_connection_that_fails_in_bursts_is_left() {
    let took = slowest(&|t| {
        if t > BAD_AT && t % 30 < 15 {
            lossy(0.6)
        } else {
            GOOD
        }
    });
    assert!(took <= 45, "{took} s");
}

#[test]
fn a_connection_that_goes_bad_just_after_a_switch_is_left() {
    let en0 = |t| if (300..400).contains(&t) { DEAD } else { GOOD };
    for seed in 1..=RUNS {
        let en1 = |t| if t > 420 { lossy(0.4) } else { GOOD };
        let found = switches(seed, 800, &[("en0", &en0), ("en1", &en1)]);
        let to: Vec<&str> = found.iter().map(|(_, to)| to.as_str()).collect();
        assert_eq!(to, ["en1", "en0"], "run {seed}: {found:?}");
        assert!(found[1].0 <= 420 + 60, "run {seed}: {found:?}");
    }
}

#[test]
fn connections_that_are_alike_are_seldom_switched() {
    let glitch = |t| if t % 600 < 6 { lossy(0.8) } else { GOOD };
    let unsteady = |_| slow(60.0, 250.0);
    for (name, en0, en1, most) in [
        ("good", &(|_| GOOD) as Course, &(|_| GOOD) as Course, 0.0),
        ("unsteady", &unsteady, &unsteady, 0.0),
        ("glitches", &glitch, &|_| GOOD, 1.0),
        (
            "one in a hundred lost",
            &|_| lossy(0.01),
            &|_| lossy(0.01),
            4.0,
        ),
        ("one in five lost", &|_| lossy(0.2), &|_| lossy(0.2), 12.0),
    ] {
        let found = hourly(en0, en1);
        assert!(found <= most, "{name}: {found} an hour");
    }
}
