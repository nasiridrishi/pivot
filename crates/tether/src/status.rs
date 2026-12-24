use std::process::{Command, ExitCode};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tetherd::ctl::{self, Request};
use tetherd::monitor::Report;
use tetherd::settings::Routing;
use tetherd::supervisor::{State, Status};

const POLL: Duration = Duration::from_millis(100);
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(clap::Args)]
pub struct StatusArgs {
    /// Print JSON
    #[arg(long)]
    json: bool,
}

pub fn status(args: &StatusArgs) -> anyhow::Result<ExitCode> {
    let status = ctl::request(&ctl::default_path()?, &Request::Status)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(ExitCode::SUCCESS);
    }
    let Some(s) = status else {
        println!("tetherd is not running");
        return Ok(ExitCode::SUCCESS);
    };
    println!("state      {}", format!("{:?}", s.state).to_lowercase());
    println!("links      {}", s.links);
    println!("routing    {}", describe_routing(&s));
    if let Some(i) = &s.interface {
        println!("interface  {i}");
        println!(
            "address    {}",
            address(i).unwrap_or_else(|| "none yet".into())
        );
        if !s.media_up {
            println!("media      down, according to the phone");
        }
    }
    if let (Some(mac), Some(mtu)) = (&s.host_mac, s.mtu) {
        println!("host MAC   {mac}  MTU {mtu}");
    }
    println!(
        "received   {} frames, {} bytes, {} errors",
        s.counters.rx_frames, s.counters.rx_bytes, s.counters.rx_errors
    );
    println!(
        "sent       {} frames, {} bytes, {} dropped",
        s.counters.tx_frames, s.counters.tx_bytes, s.counters.tx_dropped
    );
    if let Some(e) = &s.last_error {
        println!("last error {e}");
    }
    Ok(ExitCode::SUCCESS)
}

/// Returns once the interface is gone.
pub fn disconnect() -> anyhow::Result<ExitCode> {
    let path = ctl::default_path()?;
    if ctl::request(&path, &Request::Disconnect)?.is_none() {
        println!("tetherd is not running");
        return Ok(ExitCode::SUCCESS);
    }
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        match ctl::request(&path, &Request::Status)? {
            Some(s) if s.state != State::Disconnected => thread::sleep(POLL),
            _ => {
                println!("disconnected");
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
    bail!("still connected after {PATIENCE:?}");
}

#[derive(clap::Args)]
pub struct RouteArgs {
    /// When the Mac should use the phone. Without it, shows the current choice
    #[arg(value_enum)]
    routing: Option<Choice>,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Choice {
    /// Only when there is no Ethernet or Wi-Fi
    Automatic,
    /// Whenever the phone is connected, ahead of Ethernet and Wi-Fi
    Always,
    /// Only for what asks for the phone's interface
    Never,
}

/// Returns once the link follows the choice.
pub fn route(args: &RouteArgs) -> anyhow::Result<ExitCode> {
    let path = ctl::default_path()?;
    let request = match args.routing {
        None => Request::Status,
        Some(Choice::Automatic) => Request::SetRouting(Routing::Automatic),
        Some(Choice::Always) => Request::SetRouting(Routing::Always),
        Some(Choice::Never) => Request::SetRouting(Routing::Never),
    };
    let mut status = ctl::request(&path, &request)?.context("tetherd is not running")?;
    let start = Instant::now();
    while args.routing.is_some() && changing(&status) && start.elapsed() < PATIENCE {
        thread::sleep(POLL);
        status = ctl::request(&path, &Request::Status)?.context("tetherd has exited")?;
    }
    println!("{}", describe_routing(&status));
    Ok(if status.routing_error.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn changing(s: &Status) -> bool {
    s.routing_error.is_none() && s.routing.is_some_and(|r| r != s.settings.routing)
}

fn describe_routing(s: &Status) -> String {
    let choice = match s.settings.routing {
        Routing::Automatic => "automatic",
        Routing::Always => "always",
        Routing::Never => "never",
    };
    match &s.routing_error {
        Some(e) => format!("{choice}, not in effect: {e}"),
        None if changing(s) => format!("{choice}, not in effect yet"),
        None => choice.into(),
    }
}

/// One line for each connection, and what tetherd recommends.
pub fn links() -> anyhow::Result<ExitCode> {
    let status =
        ctl::request(&ctl::default_path()?, &Request::Status)?.context("tetherd is not running")?;
    let Some(report) = status.monitor else {
        println!("tetherd is not measuring the connections");
        return Ok(ExitCode::SUCCESS);
    };
    print!("{}", describe_links(&report, status.interface.as_deref()));
    Ok(ExitCode::SUCCESS)
}

fn describe_links(report: &Report, phone: Option<&str>) -> String {
    let targets: Vec<String> = report
        .targets
        .iter()
        .map(|t| format!("{} ({})", t.name, t.address))
        .collect();
    let mut text = format!("measured against {}\n", targets.join(", "));
    text += "link     state    typical   slow      jitter    lost\n";
    let ms = |us: Option<u32>| us.map_or("-".to_owned(), |us| format!("{} ms", us.div_ceil(1000)));
    for l in &report.links {
        let state = match (l.primary, l.alive) {
            (_, false) => "dead",
            (true, true) => "in use",
            (false, true) if l.limited_bps.is_some() => "slow",
            (false, true) => "ready",
        };
        let name = if phone == Some(l.interface.as_str()) {
            format!("{} (phone)", l.interface)
        } else {
            l.interface.clone()
        };
        text += &format!(
            "{name:<8} {state:<8} {:<9} {:<9} {:<9} {} of {}\n",
            ms(l.median_us),
            ms(l.slow_us),
            ms(l.jitter_us),
            l.lost,
            l.samples
        );
    }
    for l in &report.links {
        if let Some(bps) = l.limited_bps {
            let speed = bps as f64 / 1e6;
            text += &format!("{} carries only {speed:.1} Mbit/s\n", l.interface);
        }
    }
    if let Some(interface) = &report.preferred {
        text += &format!("{interface} is put first by Pivot\n");
    }
    if let Some(error) = &report.preference_error {
        text += &format!("the choice of connection is not in effect: {error}\n");
    }
    match &report.recommendation {
        Some(r) if r.urgent => {
            text += &format!(
                "the connection in use has stopped answering; `pivot switch {}` moves to one that works\n",
                r.interface
            );
        }
        Some(r) => {
            text += &format!(
                "{0} has been steadier for a while; `pivot switch {0}` moves to it\n",
                r.interface
            );
        }
        None => {}
    }
    text
}

#[derive(clap::Args)]
pub struct SwitchArgs {
    /// An interface from `pivot links`, `best` to let tetherd keep choosing the steadiest, or
    /// `auto` to let macOS choose
    interface: String,
}

pub fn switch(args: &SwitchArgs) -> anyhow::Result<ExitCode> {
    let path = ctl::default_path()?;
    if args.interface == "best" {
        ctl::request(&path, &Request::SetAutoSwitch(true))?.context("tetherd is not running")?;
        println!("tetherd switches to the steadiest connection by itself from now on");
        return Ok(ExitCode::SUCCESS);
    }
    let interface = (args.interface != "auto").then(|| args.interface.clone());
    let before = ctl::request(&path, &Request::Status)?.context("tetherd is not running")?;
    let known = before.interface == interface
        || interface
            .as_deref()
            .is_none_or(|i| tetherd::monitor::unit(i).is_some());
    if !known {
        bail!("{} is not a connection that can come first", args.interface);
    }
    ctl::request(&path, &Request::SwitchTo(interface))?.context("tetherd has exited")?;
    // The monitor acts on its next round.
    thread::sleep(Duration::from_secs(3));
    let status = ctl::request(&path, &Request::Status)?.context("tetherd has exited")?;
    let error = status
        .routing_error
        .or(status.monitor.and_then(|m| m.preference_error));
    match error {
        Some(e) => bail!("not in effect: {e}"),
        None => {
            println!("asked; `pivot links` shows which connection is in use");
            Ok(ExitCode::SUCCESS)
        }
    }
}

pub fn address(interface: &str) -> Option<String> {
    let output = Command::new("/usr/sbin/ipconfig")
        .args(["getifaddr", interface])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
