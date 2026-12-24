//! Puts Pivot on the computer and takes it off again.

use std::ffi::{OsString, c_void};
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, IPersistFile,
};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_ProgramFiles, FOLDERID_Windows, IShellLinkW, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_ALL_ACCESS, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
    SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONS_FLAG,
    SERVICE_FAILURE_ACTIONSW, SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject,
};

use crate::registry::{self, Kind, text_bytes, wide};
use crate::service::NAME;

const COMMAND: &str = "pivot.exe";
const TRAY: &str = "PivotTray.exe";
/// What Windows opens for everyone who signs in. Task Manager can turn each entry off.
const AT_SIGN_IN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
/// The entry in Settings, under the installed apps.
const APPS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Pivot";

pub fn install() -> anyhow::Result<()> {
    let own = std::env::current_exe()?;
    let from = own.parent().context("this program is in no folder")?;
    let to = known_folder(&FOLDERID_ProgramFiles)?.join("Pivot");
    let tray = from.join(TRAY);
    if !tray.is_file() {
        bail!("{TRAY} has to be in the same folder as this program");
    }
    let manager = Service::manager()?;
    let service = Service::open(&manager)?;
    if let Some(service) = &service {
        service.stop()?;
    }
    close(&to.join(TRAY))?;
    if !same(from, &to) {
        fs::create_dir_all(&to)
            .and_then(|()| fs::copy(&own, to.join(COMMAND)))
            .and_then(|_| fs::copy(&tray, to.join(TRAY)))
            .with_context(|| format!("the programs cannot be copied to {}", to.display()))?;
    }
    let command = format!("\"{}\" service", to.join(COMMAND).display());
    let service = match service {
        Some(service) => service.point_at(&command)?,
        None => Service::create(&manager, &command)?,
    };
    service.configure()?;
    service.start()?;
    let tray = to.join(TRAY);
    let text = |path: &str, name: &str, value: &str| {
        registry::write(path, false, name, Kind::Text, &text_bytes(value))
    };
    text(
        AT_SIGN_IN,
        NAME,
        &format!("\"{}\" --background", tray.display()),
    )?;
    text(APPS, "DisplayName", "Pivot")?;
    text(APPS, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    text(APPS, "DisplayIcon", &tray.display().to_string())?;
    let uninstall = format!("\"{}\" uninstall", to.join(COMMAND).display());
    text(APPS, "UninstallString", &uninstall)?;
    shortcut(&tray).context("the entry in the Start menu cannot be made")?;
    println!("Pivot is installed and measures your connections.");
    if on_the_desktop() {
        // Explorer opens it with the user's own rights rather than an administrator's.
        let explorer = known_folder(&FOLDERID_Windows)?.join("explorer.exe");
        std::process::Command::new(explorer).arg(&tray).spawn()?;
        println!("Its icon is in the tray, beside the clock.");
    } else {
        println!("Its icon is in the tray from the next sign-in, or open Pivot from Start.");
    }
    Ok(())
}

/// The installed tray app, if there is one.
pub fn tray() -> Option<PathBuf> {
    let programs = known_folder(&FOLDERID_ProgramFiles).ok()?;
    Some(programs.join("Pivot").join(TRAY)).filter(|path| path.is_file())
}

pub fn uninstall() -> anyhow::Result<()> {
    let folder = known_folder(&FOLDERID_ProgramFiles)?.join("Pivot");
    let manager = Service::manager()?;
    if let Some(service) = Service::open(&manager)? {
        service.stop()?;
        service.remove()?;
    }
    close(&folder.join(TRAY))?;
    registry::remove_value(AT_SIGN_IN, NAME)?;
    registry::remove_key(APPS)?;
    remove(&shortcut_path()?)?;
    remove(&folder.join(TRAY))?;
    remove_command(&folder).context("the program cannot be removed")?;
    println!("Pivot is off this computer, and Windows chooses the connection again.");
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Windows does not delete a program that runs, as this one may, but does rename it.
fn remove_command(folder: &Path) -> io::Result<()> {
    let command = folder.join(COMMAND);
    if remove(&command).is_err() {
        // Out of the folder, so that a Pivot installed before the restart is left alone.
        let aside = folder.with_file_name(format!("Pivot-removed-{}.exe", std::process::id()));
        fs::rename(&command, &aside)?;
        let path = wide_path(&aside);
        // SAFETY: the path is live and ends with a zero.
        if unsafe { MoveFileExW(path.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    match fs::remove_dir(folder) {
        // Something that is not Pivot's is in it.
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn same(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// From Windows rather than the environment, which the user's own programs can change.
fn known_folder(id: &GUID) -> anyhow::Result<PathBuf> {
    // SAFETY: the text is live until it is freed, which happens once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let text = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.as_ptr().cast()));
        Ok(text.into())
    }
}

fn shortcut_path() -> anyhow::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_CommonPrograms)?.join("Pivot.lnk"))
}

fn shortcut(tray: &Path) -> anyhow::Result<()> {
    // SAFETY: plain calls on objects that live until the end of the block.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(tray.as_os_str()))?;
        link.SetDescription(&HSTRING::from("Keeps you on the steadiest connection"))?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(shortcut_path()?.as_os_str()), true)?;
    }
    Ok(())
}

/// Services and programs started from afar run where no one sees a window.
fn on_the_desktop() -> bool {
    let mut session = 0;
    // SAFETY: the out-pointer is live.
    let known = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } != 0;
    known && session != 0
}

/// Ends every copy of the program at the path, and waits until it is gone.
fn close(program: &Path) -> io::Result<()> {
    // SAFETY: the handles are checked, used while open and closed once, and the records and
    // buffers are live and of the stated sizes.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all, &mut entry);
        while more != 0 {
            let rights =
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
            let process = OpenProcess(rights, 0, entry.th32ProcessID);
            if !process.is_null() {
                let mut name = [0u16; 1024];
                let mut size = name.len() as u32;
                if QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    name.as_mut_ptr(),
                    &mut size,
                ) != 0
                    && Path::new(&OsString::from_wide(&name[..size as usize])) == program
                {
                    TerminateProcess(process, 0);
                    WaitForSingleObject(process, 5000);
                }
                CloseHandle(process);
            }
            more = Process32NextW(all, &mut entry);
        }
        CloseHandle(all);
    }
    Ok(())
}

/// A handle to a service, or to what manages them all.
struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: the handle is open and closed only here.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn last_error() -> anyhow::Error {
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
        return anyhow::anyhow!(
            "Windows lets only an administrator do this; start the terminal as administrator"
        );
    }
    anyhow::Error::from(error).context("Windows did not take the service")
}

fn done(result: i32) -> anyhow::Result<()> {
    if result == 0 {
        return Err(last_error());
    }
    Ok(())
}

impl Service {
    fn checked(handle: SC_HANDLE) -> anyhow::Result<Self> {
        if handle.is_null() {
            return Err(last_error());
        }
        Ok(Self(handle))
    }

    fn manager() -> anyhow::Result<Self> {
        // SAFETY: nulls stand for this computer and its services.
        Self::checked(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS) })
    }

    fn open(manager: &Self) -> anyhow::Result<Option<Self>> {
        let name = wide(NAME);
        // SAFETY: the handle is open, and the name is live and ends with a zero.
        let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
        let missing = Some(ERROR_SERVICE_DOES_NOT_EXIST as i32);
        if handle.is_null() && io::Error::last_os_error().raw_os_error() == missing {
            return Ok(None);
        }
        Self::checked(handle).map(Some)
    }

    fn create(manager: &Self, command: &str) -> anyhow::Result<Self> {
        let (name, command) = (wide(NAME), wide(command));
        // SAFETY: the handle is open, and the texts are live and end with a zero. Nulls stand
        // for no group, no dependencies and the system's own account.
        Self::checked(unsafe {
            CreateServiceW(
                manager.0,
                name.as_ptr(),
                name.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                command.as_ptr(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
            )
        })
    }

    fn point_at(self, command: &str) -> anyhow::Result<Self> {
        let command = wide(command);
        // SAFETY: as in `create`. Nulls leave a setting as it is.
        done(unsafe {
            ChangeServiceConfigW(
                self.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                command.as_ptr(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
                null(),
            )
        })?;
        Ok(self)
    }

    fn configure(&self) -> anyhow::Result<()> {
        let mut text = wide("Measures the connections to the internet and uses the steadiest one.");
        self.set(
            SERVICE_CONFIG_DESCRIPTION,
            &SERVICE_DESCRIPTIONW {
                lpDescription: text.as_mut_ptr(),
            },
        )?;
        let mut again = [SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 5000,
        }; 3];
        self.set(
            SERVICE_CONFIG_FAILURE_ACTIONS,
            &SERVICE_FAILURE_ACTIONSW {
                // A day without trouble starts the count over.
                dwResetPeriod: 24 * 60 * 60,
                lpRebootMsg: null_mut(),
                lpCommand: null_mut(),
                cActions: again.len() as u32,
                lpsaActions: again.as_mut_ptr(),
            },
        )?;
        self.set(
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            &SERVICE_FAILURE_ACTIONS_FLAG {
                fFailureActionsOnNonCrashFailures: 1,
            },
        )?;
        // The system's account has far more privileges than changing a metric takes.
        let mut only: Vec<u16> = wide("SeChangeNotifyPrivilege");
        only.push(0);
        self.set(
            SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
            &SERVICE_REQUIRED_PRIVILEGES_INFOW {
                pmszRequiredPrivileges: only.as_mut_ptr(),
            },
        )
    }

    fn set<T>(&self, level: u32, info: &T) -> anyhow::Result<()> {
        let info: *const c_void = (&raw const *info).cast();
        // SAFETY: the handle is open, and each caller gives the record that its level takes.
        done(unsafe { ChangeServiceConfig2W(self.0, level, info) })
    }

    fn start(&self) -> anyhow::Result<()> {
        // SAFETY: the handle is open, and the service takes no arguments.
        done(unsafe { StartServiceW(self.0, 0, null()) })?;
        self.wait_for(SERVICE_RUNNING)
            .context("the service did not start")
    }

    fn stop(&self) -> anyhow::Result<()> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: the handle is open and the record is live.
        if unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_SERVICE_NOT_ACTIVE as i32) {
                return Ok(());
            }
            return Err(error).context("the service cannot be stopped");
        }
        self.wait_for(SERVICE_STOPPED)
            .context("the service did not stop")
    }

    fn wait_for(&self, state: SERVICE_STATUS_CURRENT_STATE) -> anyhow::Result<()> {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let mut status = SERVICE_STATUS::default();
            // SAFETY: the handle is open and the record is live.
            done(unsafe { QueryServiceStatus(self.0, &mut status) })?;
            if status.dwCurrentState == state {
                return Ok(());
            }
            if status.dwCurrentState == SERVICE_STOPPED {
                bail!("it stopped with error {}", status.dwWin32ExitCode);
            }
            if Instant::now() > end {
                bail!("it takes too long");
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn remove(&self) -> anyhow::Result<()> {
        // SAFETY: the handle is open.
        done(unsafe { DeleteService(self.0) })
    }
}
