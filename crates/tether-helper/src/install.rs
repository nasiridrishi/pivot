//! Puts this binary in a root-owned place and has launchd run it, and undoes that.
//!
//! Everything written is listed in `FILES` and `DIRECTORIES`, which is also everything
//! `uninstall` removes.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, chown};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::server;

const LABEL: &str = "local.andeth.helper";
const DIRECTORY: &str = "/Library/Application Support/andeth";
const BINARY: &str = "/Library/Application Support/andeth/tether-helper";
const PLIST: &str = "/Library/LaunchDaemons/local.andeth.helper.plist";
const LOG_DIRECTORY: &str = "/Library/Logs/andeth";
const LOG: &str = "/Library/Logs/andeth/helper.log";
const FILES: [&str; 3] = [PLIST, BINARY, LOG];
const DIRECTORIES: [&str; 2] = [DIRECTORY, LOG_DIRECTORY];
const LAUNCHCTL: &str = "/bin/launchctl";
const PATIENCE: Duration = Duration::from_secs(25);
const TICK: Duration = Duration::from_millis(200);

pub fn install(uid: u32) -> io::Result<()> {
    if uid == 0 {
        return Err(io::Error::other("refusing to serve root"));
    }
    for path in FILES.iter().chain(&DIRECTORIES) {
        if fs::symlink_metadata(path).is_ok() {
            return Err(io::Error::other(format!(
                "{path} exists; uninstall before installing"
            )));
        }
        check_parents(Path::new(path))?;
    }
    if server::running() {
        return Err(io::Error::other("stop the running tether-helper first"));
    }
    install_files(uid).and_then(|()| start()).inspect_err(|e| {
        eprintln!("install failed: {e}; undoing it");
        if let Err(e) = uninstall() {
            eprintln!("undo failed: {e}");
        }
    })
}

fn install_files(uid: u32) -> io::Result<()> {
    let source = std::env::current_exe()?;
    for directory in DIRECTORIES {
        fs::DirBuilder::new().mode(0o755).create(directory)?;
        // New directories take the parent's group.
        chown(directory, Some(0), Some(0))?;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o755))?;
        println!("created {directory}/");
    }
    write_new(BINARY, 0o755, &fs::read(&source)?)?;
    write_new(PLIST, 0o644, plist(uid).as_bytes())
}

fn start() -> io::Result<()> {
    launchctl(&["bootstrap", "system", PLIST])?;
    println!("started {LABEL}");
    if wait_until(server::running) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{LABEL} did not start; see {LOG}"
        )))
    }
}

/// Tolerates a partial installation.
pub fn uninstall() -> io::Result<()> {
    if loaded() {
        launchctl(&["bootout", &format!("system/{LABEL}")])?;
        if !wait_until(|| !loaded() && !server::running()) {
            return Err(io::Error::other(format!("{LABEL} did not stop")));
        }
        println!("stopped {LABEL}");
    }
    server::cleanup()?;
    for file in FILES {
        remove(file, |p| fs::remove_file(p))?;
    }
    for directory in DIRECTORIES {
        remove(directory, |p| fs::remove_dir(p))?;
    }
    Ok(())
}

fn remove(path: &str, with: impl Fn(&str) -> io::Result<()>) -> io::Result<()> {
    match with(path) {
        Ok(()) => println!("removed {path}"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io::Error::new(e.kind(), format!("{path}: {e}"))),
    }
    Ok(())
}

fn write_new(path: &str, mode: u32, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    chown(path, Some(0), Some(0))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    println!("created {path}");
    Ok(())
}

/// Anyone who can write to a parent directory can replace what is in it.
fn check_parents(path: &Path) -> io::Result<()> {
    for parent in path.ancestors().skip(1) {
        let meta = match fs::symlink_metadata(parent) {
            // Made by the installation itself.
            Err(_) if DIRECTORIES.iter().any(|d| Path::new(d) == parent) => continue,
            result => result?,
        };
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(io::Error::other(format!(
                "{} is not a directory that only root can write to",
                parent.display()
            )));
        }
    }
    Ok(())
}

fn plist(uid: u32) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{BINARY}</string>
        <string>--allow-uid</string>
        <string>{uid}</string>
        <string>--dhcp</string>
        <string>ipconfig</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardErrorPath</key>
    <string>{LOG}</string>
</dict>
</plist>
"#
    )
}

fn loaded() -> bool {
    Command::new(LAUNCHCTL)
        .args(["print", &format!("system/{LABEL}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn launchctl(args: &[&str]) -> io::Result<()> {
    let status = Command::new(LAUNCHCTL)
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("launchctl {}: {status}", args[0])))
    }
}

fn wait_until(done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        if done() {
            return true;
        }
        thread::sleep(TICK);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_is_valid() {
        let _spawning = crate::SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
        let mut child = Command::new("/usr/bin/plutil")
            .args(["-lint", "-s", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(plist(501).as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn every_parent_is_root_only() {
        for path in FILES.iter().chain(&DIRECTORIES) {
            check_parents(Path::new(path)).unwrap();
        }
    }

    #[test]
    fn a_user_writable_parent_is_refused() {
        assert!(check_parents(&std::env::temp_dir().join("x")).is_err());
        assert!(check_parents(Path::new("/tmp/x")).is_err());
    }

    #[test]
    fn root_is_not_a_client() {
        assert!(install(0).is_err());
    }
}
