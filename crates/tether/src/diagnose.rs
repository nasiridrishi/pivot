use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use andeth_proto::SOCKET_PATH;
use serde::Serialize;
use tetherd::ctl::{self, Request};
use tetherd::settings::Routing;
use tetherd::supervisor::{State, Status};

use crate::list::{self, DeviceReport};
use crate::net::{self, Interface, Lease, Route};

/// Kept by the helper for as long as interfaces it made exist.
const STATE_RECORD: &str = "/var/run/andeth/state";

#[derive(clap::Args)]
pub struct Args {
    /// Print JSON
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct Report {
    schema: u32,
    version: &'static str,
    /// Seconds since the Unix epoch.
    time: u64,
    usb: Usb,
    /// Null when no supervisor is running.
    session: Option<Status>,
    session_error: Option<String>,
    helper: Helper,
    interface: Option<Interface>,
    lease: Option<Lease>,
    default_route: Option<Route>,
    carries_default_route: bool,
    /// Not part of the current link. They may belong to other software.
    other_feth_interfaces: Vec<String>,
    stale_state_record: bool,
    installed: Installed,
    last_error: Option<String>,
    problems: Vec<String>,
}

#[derive(Serialize)]
struct Usb {
    rndis_found: bool,
    devices: Vec<DeviceReport>,
    error: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Helper {
    Reachable,
    /// The socket exists, but this user may not use it or nothing is listening.
    Unreachable,
    NotRunning,
}

#[derive(Serialize)]
struct Installed {
    helper: bool,
    launch_daemon: bool,
    launch_agent: bool,
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let report = collect();
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print(&report);
    }
    Ok(if report.problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn collect() -> Report {
    let usb = match list::collect(false, false) {
        Ok(devices) => Usb {
            rndis_found: devices.iter().any(DeviceReport::usable),
            error: devices
                .iter()
                .find_map(DeviceReport::error)
                .map(str::to_owned),
            devices,
        },
        Err(e) => Usb {
            rndis_found: false,
            devices: Vec::new(),
            error: Some(format!("{e:#}")),
        },
    };
    let (session, session_error) =
        match ctl::default_path().and_then(|p| ctl::request(&p, &Request::Status)) {
            Ok(status) => (status, None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
    let name = session.as_ref().and_then(|s| s.interface.clone());
    let interface = name.as_deref().and_then(net::interface);
    let lease = name.as_deref().and_then(net::lease);
    let default_route = net::default_route();
    let home = std::env::var("HOME").unwrap_or_default();
    let mut report = Report {
        schema: 1,
        version: env!("CARGO_PKG_VERSION"),
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        carries_default_route: name.is_some()
            && default_route.as_ref().and_then(|r| r.interface.as_ref()) == name.as_ref(),
        other_feth_interfaces: other_feths(interface.as_ref()),
        stale_state_record: exists(STATE_RECORD) && helper() != Helper::Reachable,
        last_error: session.as_ref().and_then(|s| s.last_error.clone()),
        usb,
        session,
        session_error,
        helper: helper(),
        interface,
        lease,
        default_route,
        installed: Installed {
            helper: exists("/Library/Application Support/andeth/tether-helper"),
            launch_daemon: exists("/Library/LaunchDaemons/local.andeth.helper.plist"),
            launch_agent: exists(&format!(
                "{home}/Library/LaunchAgents/local.andeth.tetherd.plist"
            )),
        },
        problems: Vec::new(),
    };
    report.problems = problems(&report);
    report
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

fn helper() -> Helper {
    if !exists(SOCKET_PATH) {
        return Helper::NotRunning;
    }
    match UnixStream::connect(SOCKET_PATH) {
        Ok(_) => Helper::Reachable,
        Err(_) => Helper::Unreachable,
    }
}

fn other_feths(current: Option<&Interface>) -> Vec<String> {
    net::interface_names()
        .into_iter()
        .filter(|n| n.starts_with("feth"))
        .filter(|n| current.is_none_or(|c| c.name != *n && c.peer.as_ref() != Some(n)))
        .collect()
}

fn problems(r: &Report) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |text: String| out.push(text);
    if let Some(e) = &r.usb.error {
        add(format!("USB: {e}"));
    } else if !r.usb.rndis_found {
        add("no phone offers RNDIS; plug it in and switch USB tethering on".into());
    }
    if r.helper != Helper::Reachable {
        add(match r.helper {
            Helper::NotRunning => "tether-helper is not running".into(),
            _ => "tether-helper does not accept connections from this user".into(),
        });
    }
    if let Some(e) = &r.session_error {
        add(format!("tetherd does not answer: {e}"));
    }
    match &r.session {
        None if r.session_error.is_none() => add("tetherd is not running".into()),
        None => {}
        Some(s) => match s.state {
            State::Disconnected => add("disconnected by request; run `tether connect`".into()),
            State::Retrying => add(format!(
                "the last link failed: {}",
                s.last_error.as_deref().unwrap_or("unknown error")
            )),
            State::Connected => {
                if !s.media_up {
                    add("the phone reports its end of the link as down".into());
                }
                if r.interface.is_none() {
                    add("tetherd is connected but its interface is gone".into());
                } else if r.lease.is_none() {
                    add("the interface has no DHCP lease".into());
                }
                if let Some(e) = &s.routing_error {
                    add(format!("the routing choice is not in effect: {e}"));
                } else if s.routing == Some(Routing::Always)
                    && r.lease.is_some()
                    && !r.carries_default_route
                {
                    add(
                        "set to always use the phone, but something else comes first, \
                         perhaps a VPN"
                            .into(),
                    );
                }
                if s.counters.rx_errors > 0 {
                    add(format!(
                        "{} bad transfers from the phone",
                        s.counters.rx_errors
                    ));
                }
            }
            State::Waiting | State::Connecting => {}
        },
    }
    if r.stale_state_record {
        add("interfaces may be left over; run `sudo tether-helper cleanup`".into());
    }
    out
}

fn print(r: &Report) {
    println!(
        "USB        {}",
        if r.usb.rndis_found {
            "RNDIS found"
        } else {
            "no RNDIS"
        }
    );
    println!("helper     {:?}", r.helper);
    match &r.session {
        None => println!("tetherd    not running"),
        Some(s) => println!("tetherd    {:?}, {} links", s.state, s.links),
    }
    if let Some(i) = &r.interface {
        println!(
            "interface  {} mtu {} {}",
            i.name,
            i.mtu.unwrap_or(0),
            if i.link_active { "active" } else { "inactive" }
        );
    }
    if let Some(l) = &r.lease {
        println!(
            "lease      {} from {}",
            l.address,
            l.server.as_deref().unwrap_or("unknown")
        );
    }
    if let Some(route) = &r.default_route {
        println!(
            "default    {}",
            route.interface.as_deref().unwrap_or("none")
        );
    }
    if let Some(e) = &r.last_error {
        println!("last error {e}");
    }
    if r.problems.is_empty() {
        println!("no problems found");
    }
    for p in &r.problems {
        println!("problem    {p}");
    }
}
