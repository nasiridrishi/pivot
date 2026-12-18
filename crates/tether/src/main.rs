mod capture;
mod connect;
mod diagnose;
mod ethernet;
mod install;
mod list;
mod net;
mod probe;
mod sniff;
mod status;

use std::io::IsTerminal;
use std::process::ExitCode;

use clap::{ArgAction, Parser, Subcommand};
use tracing::level_filters::LevelFilter;

#[derive(Parser)]
#[command(
    name = "pivot",
    about = "Compares a Mac's connections, and tethers RNDIS phones over USB"
)]
struct Cli {
    /// Log more: -v info, -vv debug, -vvv trace
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show USB descriptors and identify RNDIS interfaces
    List(list::Args),
    /// Claim the phone, run the RNDIS handshake and release it
    Probe(probe::Args),
    /// Print a line for each frame the phone sends
    Sniff(sniff::Args),
    /// Bring up a network interface for the phone, until interrupted
    Connect(connect::Args),
    /// Take the interface down and stay disconnected
    Disconnect,
    /// Show what tetherd is doing
    Status(status::StatusArgs),
    /// Show or choose when the Mac uses the phone for its traffic
    Route(status::RouteArgs),
    /// Compare the connections the Mac could use, as tetherd measures them
    Links,
    /// Make one connection carry the Mac's traffic
    Switch(status::SwitchArgs),
    /// Collect everything needed to explain a problem
    Diagnose(diagnose::Args),
    /// Connect by itself from now on, through launchd
    Install(install::Args),
    /// Undo `install`
    Uninstall(install::Args),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let level = match cli.verbose {
        0 => LevelFilter::WARN,
        1 => LevelFilter::INFO,
        2 => LevelFilter::DEBUG,
        _ => LevelFilter::TRACE,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .init();

    // Only for commands that print and exit: elsewhere a closed socket must stay an error.
    if matches!(
        cli.command,
        Command::List(_) | Command::Status(_) | Command::Links | Command::Diagnose(_)
    ) {
        // SAFETY: restores the default action for one signal.
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    }
    let result = match cli.command {
        Command::List(args) => list::run(&args),
        Command::Probe(args) => probe::run(&args),
        Command::Sniff(args) => sniff::run(&args),
        Command::Connect(args) => connect::run(&args),
        Command::Disconnect => status::disconnect(),
        Command::Status(args) => status::status(&args),
        Command::Route(args) => status::route(&args),
        Command::Links => status::links(),
        Command::Switch(args) => status::switch(&args),
        Command::Diagnose(args) => diagnose::run(&args),
        Command::Install(args) => install::install(&args),
        Command::Uninstall(args) => install::uninstall(&args),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
