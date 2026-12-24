//! Pivot as a Windows service, which measures and switches whether or not anyone is signed in.

use std::io;
use std::ptr::null_mut;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use anyhow::Context;
use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_SPECIFIC_ERROR};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows_sys::core::PWSTR;

use crate::pipe::Server;
use crate::registry::wide;
use crate::supervisor::{self, Shared};

pub const NAME: &str = "Pivot";

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Only Windows can start it so.
pub fn run() -> anyhow::Result<()> {
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the table is live until the service has stopped, and ends with an empty entry.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error())
            .context("this command is for Windows; use `pivot install` to have it started");
    }
    Ok(())
}

unsafe extern "system" fn main(_count: u32, _arguments: *mut PWSTR) {
    let name = wide(NAME);
    // SAFETY: the name is live and ends with a zero, and the handler lives as long as the
    // program.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), null_mut()) };
    if handle.is_null() {
        return;
    }
    report(handle, SERVICE_START_PENDING, 0);
    let failed = supervise(handle).is_err();
    report(handle, SERVICE_STOPPED, u32::from(failed));
}

fn supervise(handle: SERVICE_STATUS_HANDLE) -> anyhow::Result<()> {
    let shared = Arc::new(Shared::kept()?);
    let shared = SHARED.get_or_init(|| shared);
    let server = Server::new()?;
    let answering = shared.clone();
    thread::spawn(move || {
        while server.serve(|request| answering.answer(request)).is_err() {
            thread::sleep(Duration::from_secs(1));
        }
    });
    report(handle, SERVICE_RUNNING, 0);
    let done = supervisor::run(shared, |_| {});
    report(handle, SERVICE_STOP_PENDING, 0);
    done
}

unsafe extern "system" fn control(
    control: u32,
    _event: u32,
    _data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Some(shared) = SHARED.get() {
                shared.quit();
            }
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

fn report(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, error: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        // An error is what makes Windows start the service again.
        dwWin32ExitCode: if error == 0 {
            0
        } else {
            ERROR_SERVICE_SPECIFIC_ERROR
        },
        dwServiceSpecificExitCode: error,
        dwCheckPoint: 0,
        dwWaitHint: 10_000,
    };
    // SAFETY: the handle came from Windows and the status is live.
    unsafe { SetServiceStatus(handle, &status) };
}
