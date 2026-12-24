//! The `pivot` command.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use std::{io, iter};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use pivot_links::{INTERVAL, LinkReport};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

use crate::adapters::{Windows, adapters};
use crate::order::Order;
use crate::status::{Request, Status};
use crate::store::{self, Settings};
use crate::supervisor::{self, Shared, Watch};
use crate::{install, pipe, service};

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
    /// Put Pivot on this computer: the service that switches, and the tray app
    Install,
    /// Take Pivot off this computer again
    Uninstall,
    /// Say what the installed Pivot measures and does
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Put one connection first, until Windows restarts or, if Pivot is installed, for good
    Switch {
        /// Its name as `pivot links` shows it, `best` to let Pivot keep choosing, or `auto` to
        /// leave the choice to Windows
        name: String,
    },
    /// Measure every connection for a while and compare them
    Links {
        /// How long to measure
        #[arg(long, default_value_t = 20)]
        seconds: u64,
    },
    /// Measure and switch without installing anything, until stopped with Ctrl+C
    Run {
        /// Only say what it would switch to. Needs no administrator.
        #[arg(long)]
        dry_run: bool,
    },
    #[command(hide = true)]
    Service,
}

pub fn main() -> ExitCode {
    let done = match Cli::parse().command {
        Command::Install => install::install(),
        Command::Uninstall => install::uninstall(),
        Command::Status { json } => status(json),
        Command::Switch { name } => switch(&name),
        Command::Links { seconds } => links(seconds),
        Command::Run { dry_run: true } => dry_run(),
        Command::Run { dry_run: false } => run(),
        Command::Service => service::run(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pivot: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn changed(result: io::Result<()>) -> anyhow::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            bail!("Windows lets only an administrator do this; start the terminal as administrator")
        }
        other => other.context("Windows did not take the change"),
    }
}

fn status(json: bool) -> anyhow::Result<()> {
    let Some(status) = pipe::ask(&Request::Status)? else {
        bail!("Pivot's service does not run; `pivot install` puts it on this computer");
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    println!("automatic: {}", if status.automatic { "on" } else { "off" });
    print!("{}", table(&reports(&status)));
    if let Some(advice) = &status.recommendation {
        println!("steadier: {}", advice.interface);
    }
    if let Some(problem) = &status.problem {
        println!("problem: {problem}");
    }
    Ok(())
}

fn reports(status: &Status) -> Vec<LinkReport> {
    let all = status.connections.iter();
    all.map(|c| c.report.clone()).collect()
}

fn switch(name: &str) -> anyhow::Result<()> {
    let to_windows = name.eq_ignore_ascii_case("auto");
    if let Some(status) = pipe::ask(&Request::Status)? {
        let request = if to_windows {
            Request::SwitchTo(None)
        } else if name.eq_ignore_ascii_case("best") {
            Request::SetAutomatic(true)
        } else {
            let names = status.connections.iter().map(|c| &c.report.interface);
            Request::SwitchTo(Some(find(name, names)?))
        };
        pipe::ask(&request)?;
        println!("done; `pivot status` shows it");
        return Ok(());
    }
    let mut order = Order::new(Windows, store::read()?);
    if to_windows {
        changed(order.reset())?;
        println!("Windows chooses again");
        return Ok(());
    }
    let adapters = adapters().context("the network adapters cannot be listed")?;
    let name = find(name, adapters.iter().map(|a| &a.candidate.name))?;
    let luids: Vec<u64> = adapters.iter().map(|a| a.luid).collect();
    for to in adapters.iter().filter(|a| a.candidate.name == name) {
        changed(order.choose(to.luid, &luids))?;
    }
    println!("{name} comes first");
    Ok(())
}

fn find<'a>(wanted: &str, names: impl Iterator<Item = &'a String>) -> anyhow::Result<String> {
    let names: Vec<&String> = names.collect();
    match names.iter().find(|name| name.eq_ignore_ascii_case(wanted)) {
        Some(name) => Ok((*name).clone()),
        None => {
            let names: Vec<&str> = names.iter().map(|name| name.as_str()).collect();
            bail!(
                "no connection is called {wanted}; there is {}",
                names.join(", ")
            )
        }
    }
}

fn links(seconds: u64) -> anyhow::Result<()> {
    let mut watch = Watch::new(|| false);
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

/// Set when Windows may end the process: the metrics are back.
static STOPPED: AtomicBool = AtomicBool::new(false);
static RUNNING: OnceLock<Arc<Shared>> = OnceLock::new();

/// For Ctrl+C, closing the window, signing out and shutting down.
unsafe extern "system" fn stop(_event: u32) -> i32 {
    if let Some(shared) = RUNNING.get() {
        shared.quit();
    }
    // Windows ends the process when this returns, except for Ctrl+C, and after five seconds
    // in any case. The metrics have to be back before that.
    let asked = Instant::now();
    while !STOPPED.load(Ordering::SeqCst) && asked.elapsed() < Duration::from_millis(4500) {
        thread::sleep(Duration::from_millis(20));
    }
    1
}

fn run() -> anyhow::Result<()> {
    if pipe::ask(&Request::Status)?.is_some() {
        bail!("Pivot is installed and already does this; `pivot switch best` turns it on");
    }
    let shared = RUNNING.get_or_init(|| {
        Arc::new(Shared::with(Settings {
            automatic: true,
            ..Settings::default()
        }))
    });
    // SAFETY: the handler is a function that lives as long as the program.
    if unsafe { SetConsoleCtrlHandler(Some(stop), 1) } == 0 {
        return Err(io::Error::last_os_error()).context("Ctrl+C cannot be handled");
    }
    let start = Instant::now();
    let (mut in_use, mut switches, mut problem) = (None, 0, None);
    let done = supervisor::run(shared, |status| {
        let at = start.elapsed().as_secs();
        let using = status.in_use().map(|c| c.report.interface.clone());
        if using != in_use {
            let name = using.as_deref().unwrap_or("none that Pivot measures");
            println!("{at:>6} s  in use: {name}");
            in_use = using;
        }
        if status.switches.len() != switches
            && let Some(switch) = status.switches.last()
        {
            println!("{at:>6} s  switching to: {}", switch.to);
            print!("{}", table(&reports(status)));
            switches = status.switches.len();
        }
        if status.problem != problem {
            if let Some(text) = &status.problem {
                eprintln!("{at:>6} s  {text}");
            }
            problem.clone_from(&status.problem);
        }
    });
    if done.is_ok() {
        println!("stopped; Windows chooses again");
    }
    STOPPED.store(true, Ordering::SeqCst);
    done
}

fn dry_run() -> anyhow::Result<()> {
    let mut watch = Watch::new(|| false);
    let mut judge = pivot_links::Judge::default();
    let mut last = None;
    loop {
        let round = Instant::now();
        let (_, reports) = watch.measure()?;
        let advice = judge.decide(&reports, Instant::now());
        let in_use = reports.iter().find(|l| l.primary);
        let now = (
            in_use.map(|l| l.interface.clone()),
            advice.map(|a| a.interface),
        );
        if last.as_ref() != Some(&now) {
            let name = now.0.as_deref().unwrap_or("none that Pivot measures");
            println!("in use: {name}");
            if let Some(better) = &now.1 {
                println!("would switch to: {better}\n{}", table(&reports));
            }
            last = Some(now);
        }
        thread::sleep(INTERVAL.saturating_sub(round.elapsed()));
    }
}

fn table(reports: &[LinkReport]) -> String {
    let names = reports.iter().map(|l| l.interface.chars().count());
    let width = names.chain(iter::once(10)).max().unwrap_or(10);
    let ms = |us: Option<u32>| us.map_or("-".into(), |us| format!("{} ms", (us + 500) / 1000));
    let mut text = format!(
        "{:width$}  {:12}  {:8}  {:8}  {:8}  lost\n",
        "connection", "state", "typical", "slow", "jitter"
    );
    for l in reports {
        let state = match (l.primary, l.alive) {
            (true, true) => "in use",
            (true, false) => "in use, dead",
            (false, true) if l.limited_bps.is_some() => "slow",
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
    for l in reports {
        if let Some(bps) = l.limited_bps {
            let speed = bps as f64 / 1e6;
            text += &format!("{} carries only {speed:.1} Mbit/s\n", l.interface);
        }
    }
    text
}
