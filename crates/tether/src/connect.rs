use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use andeth_proto::SOCKET_PATH;
use anyhow::bail;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tetherd::ctl::{self, Request};
use tetherd::settings;
use tetherd::supervisor::{self, Shared, State, Status};

use crate::status::address;

const POLL: Duration = Duration::from_millis(250);
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(clap::Args)]
pub struct Args {
    /// The helper's socket
    #[arg(long, default_value = SOCKET_PATH, hide = true)]
    helper: PathBuf,
}

/// Uses a running tetherd if there is one, and otherwise stays in the foreground.
pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let path = ctl::default_path()?;
    if ctl::request(&path, &Request::Connect)?.is_some() {
        return wait_for_link(&path);
    }
    let shared = Arc::new(Shared::with_settings(settings::default_path()?));
    let quit = shared.clone();
    let _server = ctl::serve(&path, shared.clone(), move || quit.quit())?;
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    let on_signal = shared.clone();
    thread::spawn(move || {
        if signals.forever().next().is_some() {
            on_signal.quit();
        }
    });
    let watcher = shared.clone();
    thread::spawn(move || announce(&watcher));
    println!("press Ctrl-C to disconnect");
    supervisor::run(&shared, &tetherd::helper::Shared::new(&args.helper));
    let c = shared.status().counters;
    println!(
        "received {} frames, {} bytes, {} errors; sent {} frames, {} bytes in {} transfers, {} dropped",
        c.rx_frames, c.rx_bytes, c.rx_errors, c.tx_frames, c.tx_bytes, c.tx_transfers, c.tx_dropped
    );
    println!("disconnected");
    Ok(ExitCode::SUCCESS)
}

fn wait_for_link(path: &std::path::Path) -> anyhow::Result<ExitCode> {
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        let Some(status) = ctl::request(path, &Request::Status)? else {
            bail!("tetherd has exited");
        };
        if let Some(interface) = &status.interface
            && let Some(address) = address(interface)
        {
            println!("{interface}: address {address}");
            return Ok(ExitCode::SUCCESS);
        }
        thread::sleep(POLL);
    }
    bail!("no address within {PATIENCE:?}; see `tether status`");
}

fn announce(shared: &Shared) {
    let mut last: Option<(State, Option<String>)> = None;
    let mut addressed = false;
    loop {
        let status = shared.status();
        let key = (status.state, status.interface.clone());
        if last.as_ref() != Some(&key) {
            println!("{}", describe(&status));
            addressed = false;
            last = Some(key);
        }
        if let Some(interface) = &status.interface
            && !addressed
            && let Some(address) = address(interface)
        {
            println!("{interface}: address {address}");
            addressed = true;
        }
        thread::sleep(POLL);
    }
}

fn describe(s: &Status) -> String {
    match (s.state, &s.interface) {
        (State::Waiting, _) => "waiting for a phone with USB tethering on".into(),
        (State::Connecting, _) => "connecting".into(),
        (State::Connected, Some(i)) => format!("{i}: connected"),
        (State::Connected, None) => "connected".into(),
        (State::Retrying, _) => format!(
            "link failed, retrying: {}",
            s.last_error.as_deref().unwrap_or("unknown error")
        ),
        (State::Disconnected, _) => "disconnected".into(),
    }
}
