//! Private kernel objects shared by the portable app and its one-purpose helper.
//! No named rendezvous, command strings, input data or window identifiers.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, PathBuf, Prefix};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE},
    System::Threading::{GetProcessTimes, SetEvent, WaitForMultipleObjects},
};

pub const APP: &str = "SottoVoiceActions.exe";
pub const HELPER: &str = "SottoSkydiveMic.exe";
pub const VERSION: &str = "--sotto-mic-v1";
pub const TIMEOUT_MS: u32 = 1500;

pub struct Channel {
    pub stop: OwnedHandle,
    pub request: OwnedHandle,
    pub ready: OwnedHandle,
    pub success: OwnedHandle,
    pub refused: OwnedHandle,
    pub deadline: OwnedHandle,
    pub lifetime: OwnedHandle,
}

pub fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle() as HANDLE
}

/// # Safety
/// The caller transfers sole ownership of a newly returned Win32 handle.
pub unsafe fn own(handle: HANDLE) -> Result<OwnedHandle, ()> {
    if handle == 0 || handle == INVALID_HANDLE_VALUE {
        return Err(());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle as _) })
}

pub fn signal(event: &OwnedHandle) -> bool {
    // SAFETY: the event remains open for the call.
    unsafe { SetEvent(raw(event)) != 0 }
}

pub fn wait<const N: usize>(objects: [&OwnedHandle; N], ms: u32) -> u32 {
    let handles = objects.map(raw);
    // SAFETY: all N borrowed handles stay alive until the wait returns.
    unsafe { WaitForMultipleObjects(N as u32, handles.as_ptr(), 0, ms) }
}

pub fn creation_time(process: HANDLE) -> Result<u64, ()> {
    // SAFETY: the process handle is borrowed and all four buffers are writable.
    unsafe {
        let mut start: FILETIME = std::mem::zeroed();
        let (mut exit, mut kernel, mut user) = (start, start, start);
        if GetProcessTimes(process, &mut start, &mut exit, &mut kernel, &mut user) == 0 {
            return Err(());
        }
        Ok((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
    }
}

/// Derive both image paths locally. No path is accepted over IPC.
pub fn sibling(expected: &str, other: &str) -> Result<PathBuf, ()> {
    let exe = std::env::current_exe().map_err(|_| ())?;
    let Some(Component::Prefix(prefix)) = exe.components().next() else {
        return Err(());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || !exe.is_absolute()
        || !exe
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(std::ffi::OsStr::new(expected)))
    {
        return Err(());
    }
    Ok(exe.with_file_name(other))
}
