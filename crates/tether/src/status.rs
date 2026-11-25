use std::process::{Command, ExitCode};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::bail;
use tetherd::ctl::{self, Request};
use tetherd::supervisor::State;

const POLL: Duration = Duration::from_millis(100);
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(clap::Args)]
pub struct StatusArgs {
    /// Print JSON
    #[arg(long)]
    json: bool,
}

pub fn status(args: &StatusArgs) -> anyhow::Result<ExitCode> {
    let status = ctl::request(&ctl::default_path()?, Request::Status)?;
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
    if ctl::request(&path, Request::Disconnect)?.is_none() {
        println!("tetherd is not running");
        return Ok(ExitCode::SUCCESS);
    }
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        match ctl::request(&path, Request::Status)? {
            Some(s) if s.state != State::Disconnected => thread::sleep(POLL),
            _ => {
                println!("disconnected");
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
    bail!("still connected after {PATIENCE:?}");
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
