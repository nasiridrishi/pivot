//! The few things that Pivot keeps in the registry, all of them under keys that only
//! administrators can write to.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, NO_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_OPTION_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW, RegSetValueExW,
};

#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Binary,
    Number,
    /// UTF-16 that ends with a zero.
    Text,
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `text` as the bytes that a value of `Kind::Text` has.
pub fn text_bytes(text: &str) -> Vec<u8> {
    wide(text).into_iter().flat_map(u16::to_ne_bytes).collect()
}

fn checked(status: u32) -> io::Result<()> {
    match status {
        NO_ERROR => Ok(()),
        _ => Err(io::Error::from_raw_os_error(status as i32)),
    }
}

/// Nothing if it is not there, which is not an error.
fn unless_missing(status: u32) -> io::Result<()> {
    match status {
        ERROR_FILE_NOT_FOUND => Ok(()),
        _ => checked(status),
    }
}

/// Makes the key if there is none. A volatile one is gone when Windows restarts.
pub fn write(path: &str, volatile: bool, name: &str, kind: Kind, data: &[u8]) -> io::Result<()> {
    let (path, name) = (wide(path), wide(name));
    let options = if volatile {
        REG_OPTION_VOLATILE
    } else {
        REG_OPTION_NON_VOLATILE
    };
    let kind = match kind {
        Kind::Binary => REG_BINARY,
        Kind::Number => REG_DWORD,
        Kind::Text => REG_SZ,
    };
    let mut key: HKEY = null_mut();
    // SAFETY: the names are live and end with a zero, the data is live and of the stated
    // size, and the key is closed once and only if it was opened.
    unsafe {
        checked(RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            path.as_ptr(),
            0,
            null(),
            options,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        ))?;
        let status = RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            kind,
            data.as_ptr(),
            data.len() as u32,
        );
        RegCloseKey(key);
        checked(status)
    }
}

pub fn read(path: &str, name: &str, kind: Kind) -> io::Result<Option<Vec<u8>>> {
    let (path, name) = (wide(path), wide(name));
    let kind = match kind {
        Kind::Binary => RRF_RT_REG_BINARY,
        Kind::Number => RRF_RT_REG_DWORD,
        Kind::Text => RRF_RT_REG_SZ,
    };
    let mut data = vec![0u8; 4096];
    loop {
        let mut size = data.len() as u32;
        // SAFETY: the names are live and end with a zero, and the buffer is live and of the
        // stated size.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                name.as_ptr(),
                kind,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match status {
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA => data.resize(data.len() * 2, 0),
            _ => {
                checked(status)?;
                data.truncate(size as usize);
                return Ok(Some(data));
            }
        }
    }
}

pub fn remove_value(path: &str, name: &str) -> io::Result<()> {
    let (path, name) = (wide(path), wide(name));
    // SAFETY: the names are live and end with a zero.
    unless_missing(unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, path.as_ptr(), name.as_ptr()) })
}

/// The key must have no keys below it.
pub fn remove_key(path: &str) -> io::Result<()> {
    let path = wide(path);
    // SAFETY: the name is live and ends with a zero.
    unless_missing(unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, path.as_ptr()) })
}
