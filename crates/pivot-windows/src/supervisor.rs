//! Keeps measuring the connections and keeps the chosen one first.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use pivot_links::{
    ANCHORS, Candidate, Flow, History, INTERVAL, Judge, LinkReport, Names, Pace, Recommendation,
    aims, primary, reached, turn, without_slow,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::adapters::{Adapter, Windows, adapters};
use crate::order::Order;
use crate::ping;
use crate::status::{Connection, Request, Status, Switch, title};
use crate::store::{self, Settings};

/// How many switches a status tells of.
const REMEMBERED: usize = 20;

/// What was measured so far, one round at a time.
pub struct Watch {
    names: Arc<Names>,
    /// By name, with the interface's index: another one under an old name starts over.
    histories: HashMap<String, (u32, History)>,
    round: u16,
}

impl Watch {
    pub fn new(quitting: impl Fn() -> bool + Send + 'static) -> Self {
        let names = Arc::new(Names::default());
        names.keep_fresh(quitting);
        Self {
            names,
            histories: HashMap::new(),
            round: 0,
        }
    }

    pub fn measure(&mut self) -> anyhow::Result<(Vec<Adapter>, Vec<LinkReport>)> {
        let adapters = adapters().context("the network adapters cannot be listed")?;
        let aims = aims(&self.names);
        self.histories.retain(|name, (index, _)| {
            let mut all = adapters.iter().map(|a| &a.candidate);
            all.any(|c| c.name == *name && c.index == *index)
        });
        for Candidate { name, index, .. } in adapters.iter().map(|a| &a.candidate) {
            self.histories
                .entry(name.clone())
                .or_insert_with(|| (*index, History::default()))
                .1
                .keep_only(&aims);
        }

        self.round = self.round.wrapping_add(1);
        let targets = turn(&aims, self.round);
        let mut asked = Vec::new();
        for Candidate { name, address, .. } in adapters.iter().map(|a| &a.candidate) {
            let quiet = self.histories[name].1.is_quiet();
            let more = (quiet && !targets.contains(&ANCHORS[1])).then_some(ANCHORS[1]);
            for &target in targets.iter().chain(&more) {
                asked.push((name, *address, target));
            }
        }
        let pairs: Vec<_> = asked.iter().map(|&(_, from, to)| (from, to)).collect();
        let answers = ping::ask(&pairs);
        for (name, (_, history)) in &mut self.histories {
            let mine: Vec<_> = asked
                .iter()
                .zip(&answers)
                .filter(|((asked, ..), _)| *asked == name)
                .map(|(&(_, _, to), &reply)| (to, reply))
                .collect();
            let heard = mine.iter().any(|(_, reply)| reply.is_some());
            let replies: Vec<_> = mine
                .into_iter()
                .filter(|(to, _)| targets.contains(to))
                .collect();
            history.record(&replies, heard);
        }

        let candidates: Vec<Candidate> = adapters.iter().map(|a| a.candidate.clone()).collect();
        let primary = primary(&candidates);
        let histories: Vec<&History> = self.histories.values().map(|(_, h)| h).collect();
        let reached = reached(&aims, &histories);
        let mut reports: Vec<LinkReport> = self
            .histories
            .iter()
            .map(|(name, (_, history))| {
                history.report(name, primary.as_deref() == Some(name), &reached)
            })
            .collect();
        reports.sort_by(|a, b| a.interface.cmp(&b.interface));
        Ok((adapters, reports))
    }
}

/// What the measuring and those who ask share.
#[derive(Default)]
pub struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    settings: Settings,
    /// Whether the settings are kept for the next start.
    keeps: bool,
    connections: Vec<Connection>,
    measured: u64,
    recommendation: Option<Recommendation>,
    problem: Option<String>,
    switches: VecDeque<Switch>,
    /// Something was asked for that should not wait for the next round.
    asked: bool,
    /// Automatic was turned on: whoever does that wants the best connection now.
    woken: bool,
    quitting: bool,
}

impl State {
    fn remember(&mut self, to: &str, automatic: bool) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        if self.switches.len() == REMEMBERED {
            self.switches.pop_front();
        }
        self.switches.push_back(Switch {
            at: now.map_or(0, |time| time.as_secs()),
            to: to.to_owned(),
            automatic,
        });
    }
}

impl Shared {
    /// For the service: goes by the settings it was left with, and keeps them.
    pub fn kept() -> io::Result<Self> {
        let shared = Self::with(Settings::read()?);
        shared.lock().keeps = true;
        Ok(shared)
    }

    pub fn with(settings: Settings) -> Self {
        let shared = Self::default();
        shared.lock().settings = settings;
        shared
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn quit(&self) {
        self.lock().quitting = true;
        self.changed.notify_all();
    }

    pub fn quitting(&self) -> bool {
        self.lock().quitting
    }

    pub fn answer(&self, request: Request) -> Status {
        let mut state = self.lock();
        match request {
            Request::Status => {}
            Request::SetAutomatic(on) => {
                state.settings.automatic = on;
                state.woken = on;
                self.settle(&mut state);
            }
            Request::SetCheckSpeed(on) => {
                state.settings.check_speed = on;
                self.settle(&mut state);
            }
            Request::SwitchTo(name) => {
                let known = |name: &String| {
                    let mut all = state.connections.iter();
                    all.any(|c| c.report.interface == *name)
                };
                if name.as_ref().is_none_or(known) {
                    if let Some(name) = &name {
                        state.remember(name, false);
                    }
                    state.settings.automatic = false;
                    state.settings.chosen = name;
                    self.settle(&mut state);
                }
            }
        }
        status(&state)
    }

    fn settle(&self, state: &mut State) {
        if state.keeps
            && let Err(error) = state.settings.write()
        {
            state.problem = Some(format!("The choice could not be saved: {error}"));
        }
        state.asked = true;
        self.changed.notify_all();
    }

    /// Until the next round is due, or something was asked for. Says which.
    fn wait(&self, longest: Duration) -> bool {
        let state = self.lock();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, longest, |s| !s.asked && !s.quitting)
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut state.asked)
    }
}

fn status(state: &State) -> Status {
    Status {
        version: env!("CARGO_PKG_VERSION").into(),
        automatic: state.settings.automatic,
        check_speed: state.settings.check_speed,
        chosen: state.settings.chosen.clone(),
        connections: state.connections.clone(),
        measured: state.measured,
        recommendation: state.recommendation.clone(),
        problem: state.problem.clone(),
        switches: state.switches.iter().cloned().collect(),
    }
}

/// Runs until told to quit, and then leaves the choice to Windows again. `tell` hears of each
/// new status.
pub fn run(shared: &Arc<Shared>, mut tell: impl FnMut(&Status)) -> anyhow::Result<()> {
    let mut order = Order::new(Windows, store::read()?);
    order.reset().context("the metrics of an earlier run")?;
    let quitting = shared.clone();
    let mut watch = Watch::new(move || quitting.quitting());
    let mut judge = Judge::default();
    let mut pace = Pace::default();
    while !shared.quitting() {
        let start = Instant::now();
        let measured = watch.measure();
        let adapters = match measured {
            Ok((adapters, mut reports)) => {
                let checks = {
                    let settings = &shared.lock().settings;
                    // Someone who chooses for themselves is not helped by it, and it takes data.
                    settings.automatic && settings.check_speed
                };
                let links: Vec<(Candidate, Flow)> = adapters
                    .iter()
                    .map(|a| (a.candidate.clone(), a.flow()))
                    .collect();
                let faster = if checks {
                    pace.round(&links, &mut reports, Instant::now())
                } else {
                    pace.stop();
                    None
                };
                let steadier = judge
                    .decide(&without_slow(&reports), Instant::now())
                    .filter(|advice| {
                        let now = Instant::now();
                        !checks || advice.urgent || pace.allows(&advice.interface, &links, now)
                    });
                let advice = faster.map(Recommendation::faster).or(steadier);
                if publish(shared, &adapters, reports, advice) {
                    judge.rest(Instant::now());
                }
                adapters
            }
            Err(error) => {
                shared.lock().problem = Some(format!("{error:#}"));
                Vec::new()
            }
        };
        loop {
            keep(shared, &mut order, &adapters);
            tell(&shared.answer(Request::Status));
            if !shared.wait(INTERVAL.saturating_sub(start.elapsed())) {
                break;
            }
            if std::mem::take(&mut shared.lock().woken) {
                judge.wake();
            }
        }
    }
    order.reset().context("Windows did not take the change")
}

/// Shows what was measured, and takes the advice if Pivot is to choose. Says whether it did.
fn publish(
    shared: &Shared,
    adapters: &[Adapter],
    reports: Vec<LinkReport>,
    advice: Option<Recommendation>,
) -> bool {
    // SAFETY: a plain call.
    let now = unsafe { GetTickCount64() };
    let mut state = shared.lock();
    state.measured = now;
    state.connections = reports
        .into_iter()
        .filter_map(|report| {
            let mut all = adapters.iter();
            let adapter = all.find(|a| a.candidate.name == report.interface)?;
            Some(Connection {
                title: title(&report.interface).to_owned(),
                report,
                medium: adapter.medium,
                address: adapter.candidate.address.to_string(),
                link_speed: adapter.link_speed,
                received: adapter.received,
                sent: adapter.sent,
            })
        })
        .collect();
    if !state.settings.automatic {
        state.recommendation = advice;
        return false;
    }
    state.recommendation = None;
    if let Some(advice) = &advice {
        state.settings.chosen = Some(advice.interface.clone());
        state.remember(&advice.interface, true);
    } else {
        // One that has gone is no longer the better one when it comes back.
        let gone = |name: &String| !adapters.iter().any(|a| a.candidate.name == *name);
        if state.settings.chosen.as_ref().is_some_and(gone) {
            state.settings.chosen = None;
        }
    }
    advice.is_some()
}

fn keep(shared: &Shared, order: &mut Order<Windows>, adapters: &[Adapter]) {
    let chosen = shared.lock().settings.chosen.clone();
    let chosen = adapters
        .iter()
        .find(|a| Some(&a.candidate.name) == chosen.as_ref())
        .map(|a| a.luid);
    let present: Vec<u64> = adapters.iter().map(|a| a.luid).collect();
    let kept = order.keep(chosen, &present);
    shared.lock().problem = kept.err().map(|error| match error.kind() {
        io::ErrorKind::PermissionDenied => "Only an administrator can switch".into(),
        _ => format!("Windows did not take the switch: {error}"),
    });
}
