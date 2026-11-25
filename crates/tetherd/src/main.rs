//! Runs the supervisor in the background, as a LaunchAgent.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use andeth_proto::SOCKET_PATH;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tetherd::ctl;
use tetherd::supervisor::{self, Shared};
use tracing::info;
use tracing::level_filters::LevelFilter;

fn main() -> ExitCode {
    let mut level = LevelFilter::INFO;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-v" => level = LevelFilter::DEBUG,
            other => {
                eprintln!("unexpected {other}\nusage: tetherd [-v]");
                return ExitCode::from(2);
            }
        }
    }
    let filter = tracing_subscriber::filter::Targets::new()
        .with_default(level)
        .with_target("nusb", LevelFilter::WARN);
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(std::io::stderr),
        )
        .with(filter)
        .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = format!("{e:#}"), "fatal");
            ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let shared = Arc::new(Shared::default());
    let _server = ctl::serve(&ctl::default_path()?, shared.clone(), || {})?;
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    let on_signal = shared.clone();
    thread::spawn(move || {
        if let Some(signal) = signals.forever().next() {
            info!(signal, "stopping");
            on_signal.quit();
        }
    });
    info!(version = env!("CARGO_PKG_VERSION"), "tetherd started");
    supervisor::run(&shared, Path::new(SOCKET_PATH));
    info!("tetherd stopped");
    Ok(())
}
