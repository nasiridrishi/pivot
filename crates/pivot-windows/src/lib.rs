//! What Pivot's programs for Windows share: `pivot`, which is also the service, and the tray
//! app.

#![cfg_attr(not(windows), allow(dead_code))]

mod order;
pub mod rating;
pub mod status;

#[cfg(windows)]
mod adapters;
#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod install;
#[cfg(windows)]
mod ping;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod store;
#[cfg(windows)]
mod supervisor;

/// The number that tells versions of Windows apart: Windows 11 starts at 22000.
#[cfg(windows)]
pub fn windows_build() -> u32 {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the record is live and says its size.
    unsafe { RtlGetVersion(&mut version) };
    version.dwBuildNumber
}
