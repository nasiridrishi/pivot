//! The privileged half of andeth. It creates one feth pair, relays frames between the hidden
//! half and `tetherd`, and removes everything when the client goes away or it is told to stop.

mod bpf;
mod consts;
mod feth;
mod guardian;
mod install;
mod link;
mod rank;
mod record;
mod relay;
mod server;

use std::process::ExitCode;

use link::Dhcp;

/// One line per event on stderr.
#[macro_export]
macro_rules! log {
    ($message:literal $(, $key:ident = $value:expr)* $(,)?) => {
        eprintln!(
            concat!("tether-helper: ", $message $(, " ", stringify!($key), "={}")*)
            $(, $value)*
        )
    };
}

const USAGE: &str = "usage: tether-helper --allow-uid UID [--dhcp ipconfig|none]\n       tether-helper cleanup\n       tether-helper install --allow-uid UID\n       tether-helper uninstall";

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Serve { uid: u32, dhcp: Dhcp },
    Cleanup,
    Install { uid: u32 },
    Uninstall,
}

fn main() -> ExitCode {
    let action = match parse(std::env::args().skip(1)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("tether-helper must run as root");
        return ExitCode::FAILURE;
    }
    let result = match action {
        Action::Serve { uid, dhcp } => server::guarded(uid, dhcp),
        Action::Cleanup => server::cleanup(),
        Action::Install { uid } => install::install(uid),
        Action::Uninstall => install::uninstall(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log!("fatal", error = e);
            ExitCode::FAILURE
        }
    }
}

fn parse(args: impl Iterator<Item = String>) -> Result<Action, String> {
    let mut args = args.peekable();
    let single = match args.peek().map(String::as_str) {
        Some("cleanup") => Some(Action::Cleanup),
        Some("uninstall") => Some(Action::Uninstall),
        _ => None,
    };
    if let Some(action) = single {
        args.next();
        return match args.next() {
            None => Ok(action),
            Some(extra) => Err(format!("unexpected {extra}")),
        };
    }
    let installing = args.next_if(|a| a == "install").is_some();
    let mut uid = None;
    let mut dhcp = Dhcp::None;
    while let Some(arg) = args.next() {
        let value = args.next().ok_or(format!("{arg} needs a value"))?;
        match (arg.as_str(), value.as_str()) {
            ("--allow-uid", v) => {
                uid = Some(v.parse().map_err(|_| format!("bad uid {v}"))?);
            }
            ("--dhcp", "none") if !installing => dhcp = Dhcp::None,
            ("--dhcp", "ipconfig") if !installing => dhcp = Dhcp::Ipconfig,
            _ => return Err(format!("unexpected {arg} {value}")),
        }
    }
    let uid = uid.ok_or("--allow-uid is required")?;
    Ok(if installing {
        Action::Install { uid }
    } else {
        Action::Serve { uid, dhcp }
    })
}

/// Held by tests that start processes, because a child can inherit another test's pipe in the
/// moment before it is marked close-on-exec.
#[cfg(test)]
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Action, String> {
        parse(s.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn arguments() {
        let serve = |dhcp| Ok(Action::Serve { uid: 501, dhcp });
        assert_eq!(args("--allow-uid 501"), serve(Dhcp::None));
        assert_eq!(
            args("--dhcp ipconfig --allow-uid 501"),
            serve(Dhcp::Ipconfig)
        );
        assert_eq!(args("cleanup"), Ok(Action::Cleanup));
        assert_eq!(args("uninstall"), Ok(Action::Uninstall));
        assert_eq!(
            args("install --allow-uid 501"),
            Ok(Action::Install { uid: 501 })
        );
        for bad in [
            "",
            "--allow-uid",
            "--allow-uid x",
            "--allow-uid -1",
            "--dhcp ipconfig",
            "--allow-uid 1 --dhcp sh",
            "--allow-uid 1 --exec sh",
            "cleanup feth0",
            "install",
            "install --allow-uid 501 --dhcp none",
            "uninstall x",
        ] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }
}
