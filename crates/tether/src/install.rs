//! Installs the user's half, and asks the helper to install the system's half.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tetherd::ctl::{self, Request};
use tetherd::settings;

const LABEL: &str = "local.andeth.tetherd";
const SYSTEM_HELPER: &str = "/Library/Application Support/andeth/tether-helper";
const SYSTEM_CHANGES: [&str; 5] = [
    "/Library/Application Support/andeth/",
    SYSTEM_HELPER,
    "/Library/LaunchDaemons/local.andeth.helper.plist",
    "/Library/Logs/andeth/",
    "/Library/Logs/andeth/helper.log",
];
const APP: &str = "Pivot.app";
const COMMAND: &str = "pivot";
/// What the command was called before, which an older install left behind.
const FORMER_COMMAND: &str = "tether";
/// What the app was called before, which an older install may still have.
const FORMER_APP: &str = "andeth.app";
const APP_IDENTIFIER: &str = "local.andeth.menubar";
const OPEN: &str = "/usr/bin/open";
const LAUNCHCTL: &str = "/bin/launchctl";
const SUDO: &str = "/usr/bin/sudo";
const PATIENCE: Duration = Duration::from_secs(25);
const TICK: Duration = Duration::from_millis(200);

#[derive(clap::Args)]
pub struct Args {
    /// Show what would change, and change nothing
    #[arg(long)]
    dry_run: bool,
}

struct Paths {
    directory: PathBuf,
    bin: PathBuf,
    plist: PathBuf,
    log_directory: PathBuf,
    log: PathBuf,
    app: PathBuf,
    /// In a directory that is usually on the PATH.
    link: PathBuf,
}

impl Paths {
    fn new() -> anyhow::Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
        let directory = home.join("Library/Application Support/andeth");
        let log_directory = home.join("Library/Logs/andeth");
        Ok(Self {
            bin: directory.join("bin"),
            directory,
            plist: home.join(format!("Library/LaunchAgents/{LABEL}.plist")),
            log: log_directory.join("tetherd.log"),
            log_directory,
            app: home.join("Applications").join(APP),
            link: home.join(".local/bin").join(COMMAND),
        })
    }

    fn files(&self) -> [PathBuf; 4] {
        [
            self.plist.clone(),
            self.bin.join(COMMAND),
            self.bin.join("tetherd"),
            self.log.clone(),
        ]
    }

    /// Whether the link is absent or one that `install` made.
    fn link_is_free(&self) -> bool {
        self.is_free(&self.link, COMMAND)
    }

    fn former_link(&self) -> PathBuf {
        self.link.with_file_name(FORMER_COMMAND)
    }

    fn is_free(&self, link: &Path, command: &str) -> bool {
        match fs::read_link(link) {
            Ok(target) => target == self.bin.join(command),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        }
    }

    fn everything(&self) -> Vec<String> {
        let directories = [&self.directory, &self.bin, &self.log_directory];
        directories
            .map(|d| format!("{}/", d.display()))
            .into_iter()
            .chain(self.files().map(|f| f.display().to_string()))
            .chain([format!("{}/", self.app.display())])
            .collect()
    }
}

pub fn install(args: &Args) -> anyhow::Result<ExitCode> {
    let uid = user()?;
    let paths = Paths::new()?;
    let here = std::env::current_exe()?;
    let here = here.parent().context("no directory")?;
    let helper = here.join("tether-helper");
    let command = [
        helper.as_os_str().to_owned(),
        "install".into(),
        "--allow-uid".into(),
        uid.to_string().into(),
    ];
    println!("As you, `pivot install` creates:");
    for path in paths.everything() {
        println!("  {path}");
    }
    if paths.link_is_free() && paths.link.parent().is_some_and(Path::is_dir) {
        println!("  {}", paths.link.display());
    }
    println!("and starts {LABEL} for your login session, and the menu bar app.");
    println!("As root, it runs this, and sudo asks for your password:");
    println!("  sudo {}", show(&command));
    println!("which creates:");
    for path in SYSTEM_CHANGES {
        println!("  {path}");
    }
    println!("and starts local.andeth.helper at every boot, serving uid {uid} only.");
    if args.dry_run {
        println!("Dry run: nothing was changed.");
        return Ok(ExitCode::SUCCESS);
    }

    for name in ["tether", "tetherd", "tether-helper"] {
        if !here.join(name).is_file() {
            bail!(
                "{} is missing; run `cargo build`",
                here.join(name).display()
            );
        }
    }
    if !here.join(APP).is_dir() {
        bail!(
            "{} is missing; run scripts/build_app.sh",
            here.join(APP).display()
        );
    }
    for path in paths.files().into_iter().chain([paths.app.clone()]) {
        if path.symlink_metadata().is_ok() {
            bail!("{} exists; run `pivot uninstall` first", path.display());
        }
    }
    if ctl::request(&ctl::default_path()?, &Request::Status)?.is_some() {
        bail!("stop the running pivot or tetherd first");
    }
    if !Command::new(SUDO)
        .arg("--")
        .args(&command)
        .status()?
        .success()
    {
        bail!("the system part was not installed");
    }
    if let Err(e) = install_user(uid, here, &paths) {
        eprintln!("the user part failed, undoing it");
        if let Err(e) = uninstall_user(uid, &paths) {
            eprintln!("undo failed: {e:#}");
        }
        return Err(e.context("run `pivot uninstall` to remove the system part"));
    }
    println!("installed; run {} status", show(&[paths.bin.join(COMMAND)]));
    Ok(ExitCode::SUCCESS)
}

pub fn uninstall(args: &Args) -> anyhow::Result<ExitCode> {
    let uid = user()?;
    let paths = Paths::new()?;
    let settings_file = settings::default_path()?;
    if args.dry_run {
        println!("As you, `pivot uninstall` stops {LABEL} and removes:");
        for path in paths.everything() {
            println!("  {path}");
        }
        println!("  {}", settings_file.display());
        println!("  {}, if `install` made it", paths.link.display());
        println!("As root, through sudo, it stops local.andeth.helper and removes:");
        for path in SYSTEM_CHANGES {
            println!("  {path}");
        }
        println!("Dry run: nothing was changed.");
        return Ok(ExitCode::SUCCESS);
    }
    uninstall_user(uid, &paths)?;
    if Path::new(SYSTEM_HELPER).exists() {
        let status = Command::new(SUDO)
            .args(["--", SYSTEM_HELPER, "uninstall"])
            .status()?;
        if !status.success() {
            bail!("the system part was not removed");
        }
    }
    println!("uninstalled");
    Ok(ExitCode::SUCCESS)
}

fn install_user(uid: u32, here: &Path, paths: &Paths) -> anyhow::Result<()> {
    for directory in [&paths.bin, &paths.log_directory] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
    }
    if let Some(agents) = paths.plist.parent() {
        fs::create_dir_all(agents)?;
    }
    for name in [COMMAND, "tetherd"] {
        write_new(&paths.bin.join(name), 0o755, &fs::read(here.join(name))?)?;
    }
    write_new(&paths.plist, 0o644, plist(paths).as_bytes())?;
    let target = format!("gui/{uid}");
    launchctl(&["bootstrap", &target, &paths.plist.to_string_lossy()])?;
    println!("started {LABEL}");
    let socket = ctl::default_path()?;
    if !wait_until(|| matches!(ctl::request(&socket, &Request::Status), Ok(Some(_)))) {
        bail!("tetherd did not start; see {}", paths.log.display());
    }
    if paths.link_is_free()
        && paths.link.parent().is_some_and(Path::is_dir)
        && paths.link.symlink_metadata().is_err()
    {
        symlink(paths.bin.join(COMMAND), &paths.link)?;
        println!("created {}", paths.link.display());
    }
    copy_tree(&here.join(APP), &paths.app)?;
    println!("created {}/", paths.app.display());
    if !Command::new(OPEN).arg(&paths.app).status()?.success() {
        eprintln!("could not open {}", paths.app.display());
    }
    Ok(())
}

fn uninstall_user(uid: u32, paths: &Paths) -> anyhow::Result<()> {
    for app in [paths.app.clone(), paths.app.with_file_name(FORMER_APP)] {
        if let Err(e) = remove_app(&app) {
            eprintln!("{e:#}");
        }
    }
    let former = paths.former_link();
    if paths.is_free(&former, FORMER_COMMAND) {
        remove(&former, |p| fs::remove_file(p))?;
    }
    remove(&paths.bin.join(FORMER_COMMAND), |p| fs::remove_file(p))?;
    if paths.link_is_free() {
        remove(&paths.link, |p| fs::remove_file(p))?;
    }
    let target = format!("gui/{uid}/{LABEL}");
    if loaded(&target) {
        launchctl(&["bootout", &target])?;
        if !wait_until(|| !loaded(&target)) {
            bail!("{LABEL} did not stop");
        }
        println!("stopped {LABEL}");
    }
    for file in paths.files() {
        remove(&file, |p| fs::remove_file(p))?;
    }
    // Left behind only if tetherd was killed.
    remove(&ctl::default_path()?, |p| fs::remove_file(p))?;
    remove(&settings::default_path()?, |p| fs::remove_file(p))?;
    for directory in [&paths.bin, &paths.directory, &paths.log_directory] {
        remove(directory, |p| fs::remove_dir(p))?;
    }
    Ok(())
}

/// Refuses anything that is not the menu bar app.
fn remove_app(app: &Path) -> anyhow::Result<()> {
    if app.symlink_metadata().is_err() {
        return Ok(());
    }
    let info = fs::read_to_string(app.join("Contents/Info.plist")).unwrap_or_default();
    if app.is_symlink() || !info.contains(&format!("<string>{APP_IDENTIFIER}</string>")) {
        bail!("{} is not the Pivot app; leaving it", app.display());
    }
    // Also quits the running app. Failure leaves at most a login item, which it reports.
    for name in ["Pivot", "Andeth"] {
        let program = app.join("Contents/MacOS").join(name);
        if program.is_file() {
            let _ = Command::new(program).arg("--leave").status();
        }
    }
    remove(app, |p| fs::remove_dir_all(p))
}

fn copy_tree(from: &Path, to: &Path) -> anyhow::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(to).with_context(|| format!("could not create {}", to.display()))?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn remove(path: &Path, with: impl Fn(&Path) -> io::Result<()>) -> anyhow::Result<()> {
    match with(path) {
        Ok(()) => println!("removed {}", path.display()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("could not remove {}", path.display())),
    }
    Ok(())
}

fn write_new(path: &Path, mode: u32, bytes: &[u8]) -> anyhow::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
        .with_context(|| format!("could not write {}", path.display()))?;
    println!("created {}", path.display());
    Ok(())
}

fn plist(paths: &Paths) -> String {
    let program = escape(&paths.bin.join("tetherd").to_string_lossy());
    let log = escape(&paths.log.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn user() -> anyhow::Result<u32> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        bail!("run this as yourself; it asks for sudo when it needs it");
    }
    Ok(uid)
}

fn show(command: &[impl AsRef<std::ffi::OsStr>]) -> String {
    let quoted: Vec<String> = command
        .iter()
        .map(|word| {
            let word = word.as_ref().to_string_lossy();
            if word.contains(' ') {
                format!("\"{word}\"")
            } else {
                word.into_owned()
            }
        })
        .collect();
    quoted.join(" ")
}

fn loaded(target: &str) -> bool {
    Command::new(LAUNCHCTL)
        .args(["print", target])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn launchctl(args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new(LAUNCHCTL).args(args).status()?;
    if !status.success() {
        bail!("launchctl {} failed: {status}", args[0]);
    }
    Ok(())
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
    fn only_the_menu_bar_app_is_removed() {
        let base = std::env::temp_dir().join(format!("andeth-app-{}", std::process::id()));
        let source = base.join("source");
        fs::create_dir_all(source.join("Contents")).unwrap();
        let info = source.join("Contents/Info.plist");
        fs::write(&info, "<string>com.example.other</string>").unwrap();
        let copy = base.join("made/copy");
        copy_tree(&source, &copy).unwrap();
        assert!(remove_app(&copy).is_err());
        assert!(copy.exists());
        fs::write(
            copy.join("Contents/Info.plist"),
            format!("<string>{APP_IDENTIFIER}</string>"),
        )
        .unwrap();
        remove_app(&copy).unwrap();
        assert!(!copy.exists());
        remove_app(&copy).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_plist_is_valid_even_with_an_awkward_home() {
        let base = PathBuf::from("/Users/a & b <c>/Library");
        let paths = Paths {
            directory: base.clone(),
            bin: base.join("bin"),
            plist: base.join("p"),
            log_directory: base.clone(),
            log: base.join("log"),
            app: base.join("app"),
            link: base.join("link"),
        };
        let mut child = Command::new("/usr/bin/plutil")
            .args(["-lint", "-s", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(plist(&paths).as_bytes()).unwrap();
        drop(stdin);
        assert!(child.wait().unwrap().success());
    }
}
