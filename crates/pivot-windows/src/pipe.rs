//! The pipe through which programs on this computer ask the service.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use anyhow::Context;
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE,
    INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows_sys::core::w;

use crate::status::{Request, Status};

const NAME: &str = r"\\.\pipe\Pivot";
const TIMEOUT: Duration = Duration::from_secs(2);
const LONGEST: usize = 64 * 1024;
const SIZE: u32 = 4096;
/// Reading and writing without the right to make another end of the pipe, which would let a
/// program answer in the service's place.
const TALK: u32 = 0x0012_019B;

/// The service's end. One asks at a time, and each has `TIMEOUT` to do so.
pub struct Server {
    pipe: OwnedHandle,
    event: OwnedHandle,
}

impl Server {
    /// Fails if another program has a pipe of the name.
    pub fn new() -> io::Result<Self> {
        // Everything for Windows itself and administrators, and talking for whoever is signed
        // in at the computer or over Remote Desktop.
        let rules = w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;IU)");
        let name = crate::registry::wide(NAME);
        // SAFETY: the texts are live and end with a zero, the descriptor is freed once after
        // its last use, and each handle is checked before something owns it.
        unsafe {
            let mut descriptor = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rules,
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let security = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let pipe = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                SIZE,
                SIZE,
                0,
                &security,
            );
            let error = io::Error::last_os_error();
            LocalFree(descriptor);
            if pipe == INVALID_HANDLE_VALUE {
                return Err(error);
            }
            let pipe = OwnedHandle::from_raw_handle(pipe);
            let event = CreateEventW(null(), 1, 0, null());
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                pipe,
                event: OwnedHandle::from_raw_handle(event),
            })
        }
    }

    /// Answers whoever asks, until the process ends.
    pub fn serve(&self, answer: impl Fn(Request) -> Status) -> io::Result<()> {
        loop {
            // SAFETY: the pipe is open, and `finish` keeps the record live until it is done.
            let connected = self.finish(INFINITE, |pipe, record, _| unsafe {
                ConnectNamedPipe(pipe, record)
            });
            match connected {
                Err(e) if e.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) => return Err(e),
                _ => {}
            }
            // A client that breaks off or asks nonsense is its own problem.
            let _ = self.talk(&answer);
            // SAFETY: the pipe is open.
            unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) };
        }
    }

    fn talk(&self, answer: &impl Fn(Request) -> Status) -> io::Result<()> {
        let end = Instant::now() + TIMEOUT;
        let left = || end.saturating_duration_since(Instant::now()).as_millis() as u32;
        let mut line = Vec::new();
        while !line.contains(&b'\n') {
            if line.len() > LONGEST {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut part = [0u8; SIZE as usize];
            // SAFETY: `finish` returns only when Windows no longer uses the buffer.
            let read = self.finish(left(), |pipe, record, count| unsafe {
                ReadFile(pipe, part.as_mut_ptr(), SIZE, count, record)
            })?;
            line.extend_from_slice(&part[..read as usize]);
        }
        let mut reply = serde_json::to_vec(&answer(serde_json::from_slice(&line)?))?;
        reply.push(b'\n');
        let mut rest = &reply[..];
        while !rest.is_empty() {
            // SAFETY: as above.
            let written = self.finish(left(), |pipe, record, count| unsafe {
                WriteFile(pipe, rest.as_ptr(), rest.len() as u32, count, record)
            })?;
            rest = &rest[written as usize..];
        }
        // The client closes when it has read it all. Disconnecting sooner would throw away
        // what it has not.
        let mut none = [0u8; 1];
        // SAFETY: as above.
        let closed = self.finish(left(), |pipe, record, count| unsafe {
            ReadFile(pipe, none.as_mut_ptr(), 1, count, record)
        });
        match closed {
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(()),
            other => other.map(|_| ()),
        }
    }

    /// Starts something on the pipe and waits until it is done, or has been called off.
    fn finish(
        &self,
        timeout: u32,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED, *mut u32) -> i32,
    ) -> io::Result<u32> {
        let pipe = self.pipe.as_raw_handle();
        let mut record = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..Default::default()
        };
        let mut count = 0;
        if start(pipe, &mut record, &mut count) != 0 {
            return Ok(count);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
        // SAFETY: the handles are open, and the record is live until the last call, which
        // waits for Windows to be done with it.
        unsafe {
            if WaitForSingleObject(record.hEvent, timeout) != WAIT_OBJECT_0 {
                CancelIoEx(pipe, &record);
            }
            if GetOverlappedResult(pipe, &record, &mut count, 1) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(count)
    }
}

/// Nothing if the service does not run.
pub fn ask(request: &Request) -> anyhow::Result<Option<Status>> {
    let Some(mut pipe) = open().context("the service cannot be reached")? else {
        return Ok(None);
    };
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    pipe.write_all(&line)
        .context("the service did not listen")?;
    let mut reply = String::new();
    BufReader::new(pipe.take(LONGEST as u64))
        .read_line(&mut reply)
        .context("the service did not answer")?;
    let status = serde_json::from_str(&reply)
        .context("this program and the service are of different versions")?;
    Ok(Some(status))
}

fn open() -> io::Result<Option<File>> {
    let end = Instant::now() + TIMEOUT;
    loop {
        let opened = OpenOptions::new()
            .access_mode(TALK)
            // Whoever answers learns who asks, but cannot act for them.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(NAME);
        match opened {
            Ok(pipe) => return Ok(Some(pipe)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
}
