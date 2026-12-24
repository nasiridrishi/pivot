//! The metrics that were changed, kept where a later run finds them.
//!
//! They are in the registry because only administrators can write to this part of it. Anyone
//! can make a folder in `ProgramData`, and could have an administrator's run write through it
//! to another place. The key is volatile: it is gone when Windows restarts, as are the
//! changes that it is there to undo.

use std::io;
use std::ptr::{null, null_mut};

use anyhow::Context;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, NO_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_BINARY, REG_OPTION_VOLATILE, RRF_RT_REG_BINARY,
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegGetValueW, RegSetValueExW,
};
use windows_sys::core::{PCWSTR, w};

use crate::order::Saved;

const KEY: PCWSTR = w!("SOFTWARE\\Pivot");
const VALUE: PCWSTR = w!("ChangedMetrics");

fn checked(status: u32) -> io::Result<()> {
    match status {
        NO_ERROR => Ok(()),
        _ => Err(io::Error::from_raw_os_error(status as i32)),
    }
}

pub fn write(saved: &[Saved]) -> io::Result<()> {
    if saved.is_empty() {
        // SAFETY: the name is live and ends with a zero.
        return match unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, KEY) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => checked(status),
        };
    }
    let bytes = serde_json::to_vec(saved)?;
    let mut key: HKEY = null_mut();
    // SAFETY: the names are live and end with a zero, the bytes are live and of the stated
    // size, and the key is closed once and only if it was opened.
    unsafe {
        checked(RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            KEY,
            0,
            null(),
            REG_OPTION_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        ))?;
        let status = RegSetValueExW(
            key,
            VALUE,
            0,
            REG_BINARY,
            bytes.as_ptr(),
            bytes.len() as u32,
        );
        RegCloseKey(key);
        checked(status)
    }
}

/// The metrics that an earlier run changed and did not put back.
pub fn read() -> anyhow::Result<Vec<Saved>> {
    let mut bytes = vec![0u8; 4096];
    loop {
        let mut size = bytes.len() as u32;
        // SAFETY: the names are live and end with a zero, and the buffer is live and of the
        // stated size.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                KEY,
                VALUE,
                RRF_RT_REG_BINARY,
                null_mut(),
                bytes.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => return Ok(Vec::new()),
            ERROR_MORE_DATA => bytes.resize(bytes.len() * 2, 0),
            _ => {
                checked(status).context("the changed metrics cannot be read")?;
                return serde_json::from_slice(&bytes[..size as usize])
                    .context("the changed metrics cannot be understood");
            }
        }
    }
}
