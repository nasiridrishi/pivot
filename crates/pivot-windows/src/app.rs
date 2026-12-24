use std::collections::HashMap;
use std::io;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use pivot_links::{
    ANCHORS, Candidate, History, INTERVAL, Judge, LinkReport, Names, aims, primary, reached, turn,
};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

use crate::adapters::{Adapter, Windows, adapters};
use crate::order::Order;
use crate::{ping, store};

#[derive(Parser)]
#[command(
    name = "pivot",
    version,
    about = "Compares this computer's connections and uses the better one"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure every connection for a while and compare them
    Links {
        /// How long to measure
        #[arg(long, default_value_t = 20)]
        seconds: u64,
    },
    /// Keep measuring, and switch to the better connection until stopped with Ctrl+C
    Run {
        /// Only say what it would switch to. Needs no administrator.
        #[arg(long)]
        dry_run: bool,
    },
    /// Put one connection first, until Windows restarts
    Switch {
        /// Its name as `pivot links` shows it, or `auto` to leave the choice to Windows
        name: String,
    },
}

/// Set by Ctrl+C, closing the window, signing out or shutting down.
static STOPPING: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn stop(_event: u32) -> i32 {
    STOPPING.store(true, Ordering::SeqCst);
    // Windows ends the process when this returns, except for Ctrl+C, and after five seconds
    // in any case. The metrics have to be back before that.
    let asked = Instant::now();
    while !STOPPED.load(Ordering::SeqCst) && asked.elapsed() < Duration::from_millis(4500) {
        thread::sleep(Duration::from_millis(20));
    }
    1
}

pub fn main() -> ExitCode {
    let done = match Cli::parse().command {
        Command::Links { seconds } => links(seconds),
        Command::Run { dry_run } => run(dry_run),
        Command::Switch { name } => switch(&name),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pivot: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn quitting() -> bool {
    STOPPING.load(Ordering::SeqCst)
}

fn changed(result: io::Result<()>) -> anyhow::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            bail!("Windows lets only an administrator do this; start the terminal as administrator")
        }
        other => other.context("Windows did not take the change"),
    }
}

/// What was measured so far, one round at a time.
struct Watch {
    names: Arc<Names>,
    /// By name, with the interface's index: another one under an old name starts over.
    histories: HashMap<String, (u32, History)>,
    round: u16,
}

impl Watch {
    fn new() -> Self {
        let names = Arc::new(Names::default());
        names.keep_fresh(quitting);
        Self {
            names,
            histories: HashMap::new(),
            round: 0,
        }
    }

    fn measure(&mut self) -> anyhow::Result<(Vec<Adapter>, Vec<LinkReport>)> {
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

fn links(seconds: u64) -> anyhow::Result<()> {
    let mut watch = Watch::new();
    let start = Instant::now();
    eprintln!("measuring for {seconds} seconds");
    let reports = loop {
        let round = Instant::now();
        let (_, reports) = watch.measure()?;
        if start.elapsed() + INTERVAL > Duration::from_secs(seconds) {
            break reports;
        }
        thread::sleep(INTERVAL.saturating_sub(round.elapsed()));
    };
    if reports.is_empty() {
        bail!("no connection to the internet was found");
    }
    print!("{}", table(&reports));
    Ok(())
}

fn table(reports: &[LinkReport]) -> String {
    let width = reports.iter().map(|l| l.interface.chars().count()).max();
    let width = width.unwrap_or(0).max(10);
    let ms = |us: Option<u32>| us.map_or("-".into(), |us| format!("{} ms", (us + 500) / 1000));
    let mut text = format!(
        "{:width$}  {:12}  {:8}  {:8}  {:8}  lost\n",
        "connection", "state", "typical", "slow", "jitter"
    );
    for l in reports {
        let state = match (l.primary, l.alive) {
            (true, true) => "in use",
            (true, false) => "in use, dead",
            (false, true) => "ready",
            (false, false) => "dead",
        };
        text += &format!(
            "{:width$}  {state:12}  {:8}  {:8}  {:8}  {} of {}\n",
            l.interface,
            ms(l.median_us),
            ms(l.slow_us),
            ms(l.jitter_us),
            l.lost,
            l.samples
        );
    }
    text
}

fn luids(adapters: &[Adapter]) -> Vec<u64> {
    adapters.iter().map(|a| a.luid).collect()
}

fn run(dry_run: bool) -> anyhow::Result<()> {
    // SAFETY: the handler is a function that lives as long as the program.
    if unsafe { SetConsoleCtrlHandler(Some(stop), 1) } == 0 {
        return Err(io::Error::last_os_error()).context("Ctrl+C cannot be handled");
    }
    let mut order = Order::new(Windows, if dry_run { Vec::new() } else { store::read()? });
    if order.is_changed() {
        changed(order.reset())?;
    }
    let done = watch(&mut order, dry_run);
    let undone = if dry_run {
        Ok(())
    } else {
        changed(order.reset())
    };
    if undone.is_ok() && !dry_run {
        println!("stopped; Windows chooses again");
    }
    STOPPED.store(true, Ordering::SeqCst);
    done.and(undone)
}

fn watch(order: &mut Order<Windows>, dry_run: bool) -> anyhow::Result<()> {
    let mut watch = Watch::new();
    let mut judge = Judge::default();
    let start = Instant::now();
    let mut shown = None;
    while !quitting() {
        let round = Instant::now();
        let (adapters, reports) = watch.measure()?;
        let in_use = reports.iter().find(|l| l.primary).map(|l| &l.interface);
        if in_use != shown.as_ref() {
            let name = in_use.map_or("none that Pivot measures", String::as_str);
            println!("{:>6} s  in use: {name}", start.elapsed().as_secs());
            shown = in_use.cloned();
        }
        if let Some(advice) = judge.decide(&reports, Instant::now())
            && let Some(to) = adapters
                .iter()
                .find(|a| a.candidate.name == advice.interface)
        {
            println!(
                "{:>6} s  {}: {}\n{}",
                start.elapsed().as_secs(),
                if dry_run {
                    "would switch to"
                } else {
                    "switching to"
                },
                advice.interface,
                table(&reports)
            );
            if !dry_run {
                changed(order.choose(to.luid, &luids(&adapters)))?;
            }
            judge.rest(Instant::now());
        }
        thread::sleep(INTERVAL.saturating_sub(round.elapsed()));
    }
    Ok(())
}

fn switch(name: &str) -> anyhow::Result<()> {
    let mut order = Order::new(Windows, store::read()?);
    if name.eq_ignore_ascii_case("auto") {
        changed(order.reset())?;
        println!("Windows chooses again");
        return Ok(());
    }
    let adapters = adapters().context("the network adapters cannot be listed")?;
    let Some(to) = adapters
        .iter()
        .find(|a| a.candidate.name.eq_ignore_ascii_case(name))
    else {
        let names: Vec<&str> = adapters.iter().map(|a| a.candidate.name.as_str()).collect();
        bail!(
            "no connection is called {name}; there is {}",
            names.join(", ")
        );
    };
    changed(order.choose(to.luid, &luids(&adapters)))?;
    println!("{} comes first", to.candidate.name);
    Ok(())
}
