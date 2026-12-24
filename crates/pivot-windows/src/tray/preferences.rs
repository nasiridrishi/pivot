//! How this user has Windows and Pivot set up.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR, w};

const OWN: PCWSTR = w!(r"Software\Pivot");
const NOTIFIES: PCWSTR = w!("Notifies");

fn number(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the names are static, and the value is live and of the stated size.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

/// Of the taskbar and what opens from it, which may differ from the apps.
pub fn is_dark() -> bool {
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    number(key, w!("SystemUsesLightTheme")) == Some(0)
}

/// Whether the user lets Windows animate things.
pub fn moves() -> bool {
    let mut on = BOOL(1);
    // SAFETY: the out-value is live and of the type that the question takes.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_err() || on.as_bool()
}

pub fn notifies() -> bool {
    number(OWN, NOTIFIES).is_some_and(|on| on != 0)
}

pub fn set_notifies(on: bool) {
    let value = u32::from(on);
    // SAFETY: the names are static, and the value is live and of the stated size.
    let _ = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            OWN,
            NOTIFIES,
            REG_DWORD.0,
            Some((&raw const value).cast()),
            size_of::<u32>() as u32,
        )
    };
}
