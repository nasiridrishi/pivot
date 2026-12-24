//! Asks the service on a thread of its own, so that the panel never waits for it.

use std::os::windows::process::CommandExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use pivot_windows::pipe;
use pivot_windows::status::{Request, Status};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE, WM_APP};
use windows::core::{HSTRING, PCWSTR, w};

/// Carries a `Box<Service>` to the window.
pub const HEARD: u32 = WM_APP + 1;
/// Carries whether it worked.
pub const INSTALLED: u32 = WM_APP + 2;

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Service {
    #[default]
    Unknown,
    Running(Status),
    NotRunning,
    Failed(String),
}

pub struct Client {
    requests: Sender<Request>,
    watched: Arc<AtomicBool>,
}

impl Client {
    pub fn new(window: HWND) -> Self {
        let (requests, asked) = channel();
        let watched = Arc::new(AtomicBool::new(false));
        let (window, seen) = (window.0 as isize, watched.clone());
        thread::spawn(move || ask(window, &asked, &seen));
        Self { requests, watched }
    }

    pub fn send(&self, request: Request) {
        // The thread ends only with the program.
        let _ = self.requests.send(request);
    }

    /// Asks more often while someone looks.
    pub fn watch(&self, on: bool) {
        self.watched.store(on, Ordering::Relaxed);
        if on {
            self.send(Request::Status);
        }
    }
}

fn ask(window: isize, asked: &Receiver<Request>, watched: &AtomicBool) {
    let mut request = Request::Status;
    loop {
        let heard = match pipe::ask(&request) {
            Ok(Some(status)) => Service::Running(status),
            Ok(None) => Service::NotRunning,
            Err(error) => Service::Failed(format!("{error:#}")),
        };
        post(window, HEARD, Box::into_raw(Box::new(heard)) as isize);
        let seconds = if watched.load(Ordering::Relaxed) {
            1
        } else {
            3
        };
        request = match asked.recv_timeout(Duration::from_secs(seconds)) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => Request::Status,
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

fn post(window: isize, message: u32, data: isize) {
    let window = HWND(window as *mut _);
    // SAFETY: a window that is gone makes this fail, and then the program ends.
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(data)) };
}

/// Runs `pivot install`, for which Windows asks the user, and says how it went.
pub fn install(window: HWND) {
    let window = window.0 as isize;
    thread::spawn(move || {
        let worked = run_installer().unwrap_or(false);
        post(window, INSTALLED, isize::from(worked));
    });
}

fn run_installer() -> windows::core::Result<bool> {
    let program = std::env::current_exe().unwrap_or_default();
    let program = HSTRING::from(program.with_file_name("pivot.exe").as_os_str());
    let mut call = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: w!("install"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let mut code = 1;
    // SAFETY: the texts are live and end with a zero, and the process is closed once.
    unsafe {
        ShellExecuteExW(&mut call)?;
        WaitForSingleObject(call.hProcess, INFINITE);
        GetExitCodeProcess(call.hProcess, &mut code)?;
        CloseHandle(call.hProcess)?;
    }
    Ok(code == 0)
}

/// Opens the copy that the installer made, unless this is it. Says whether it did.
pub fn open_installed() -> bool {
    let Some(installed) = pivot_windows::install::tray() else {
        return false;
    };
    let own = std::env::current_exe().and_then(|path| path.canonicalize());
    if installed.canonicalize().ok() == own.ok() {
        return false;
    }
    let mut command = std::process::Command::new(installed);
    command.creation_flags(0).spawn().is_ok()
}
