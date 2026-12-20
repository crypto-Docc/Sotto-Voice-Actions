//! Explicit, non-elevated launch of the portable WAV recorder.
#![cfg(windows)]

use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    process::{Command, Stdio},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::Threading::{
        OpenMutexW, ReleaseMutex, WaitForSingleObject, MUTEX_MODIFY_STATE,
        SYNCHRONIZATION_SYNCHRONIZE,
    },
};

const IMAGE: &str = "SottoTakes.exe";
const UNAVAILABLE: &str = "unavailable";
static LAUNCH: Mutex<()> = Mutex::new(());

fn owned_elsewhere(mutex: &OwnedHandle) -> Result<bool, &'static str> {
    let handle = mutex.as_raw_handle() as HANDLE;
    // SAFETY: the handle stays live. Both success codes grant ownership to
    // this thread, which must release it before closing the handle.
    unsafe {
        match WaitForSingleObject(handle, 0) {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 | WAIT_ABANDONED => {
                if ReleaseMutex(handle) == 0 {
                    Err(UNAVAILABLE)
                } else {
                    Ok(false)
                }
            }
            _ => Err(UNAVAILABLE),
        }
    }
}

fn recording() -> Result<bool, &'static str> {
    // SAFETY: the name is a static UTF-16 literal. Never create the mutex
    // here or retain a handle that would extend the recorder's lifetime.
    unsafe {
        let handle = OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE,
            0,
            windows_sys::w!(r"Local\SottoTakes-FLStudio"),
        );
        if handle == 0 {
            return if GetLastError() == ERROR_FILE_NOT_FOUND {
                Ok(false)
            } else {
                Err(UNAVAILABLE)
            };
        }
        owned_elsewhere(&OwnedHandle::from_raw_handle(handle as _))
    }
}

/// A query failure must not allow competing microphone use.
pub(crate) fn active() -> bool {
    recording().unwrap_or(true)
}

fn pin(path: &Path, directory: bool) -> Result<File, &'static str> {
    let mut options = OpenOptions::new();
    if directory {
        options
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    } else {
        options
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|_| UNAVAILABLE)?;
    let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (directory && !meta.is_dir())
        || (!directory && !meta.is_file())
    {
        return Err(UNAVAILABLE);
    }
    Ok(file)
}

fn launch_checked(
    dir: &Path,
    expected: Option<&str>,
    mut busy: impl FnMut() -> Result<bool, &'static str>,
    launch: impl FnOnce(&mut Command) -> std::io::Result<()>,
) -> Result<(), &'static str> {
    if busy()? {
        return Err("busy");
    }
    let expected = expected
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(UNAVAILABLE)?;
    let Some(Component::Prefix(prefix)) = dir.components().next() else {
        return Err(UNAVAILABLE);
    };
    if !dir.is_absolute() || !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
        return Err(UNAVAILABLE);
    }
    // Walk from the drive down, rejecting junctions before opening descendants.
    // Keep the directory, marker and image handles through CreateProcess.
    let paths: Vec<_> = dir.ancestors().collect();
    let mut directories = Vec::new();
    for path in paths.into_iter().rev().skip(1) {
        directories.push(pin(path, true)?);
    }
    let _marker = pin(&dir.join("portable.flag"), false)?;
    let image = dir.join(IMAGE);
    let mut file = pin(&image, false)?;
    let mut digest = Sha256::new();
    let mut chunk = [0u8; 16384];
    loop {
        let n = file.read(&mut chunk).map_err(|_| UNAVAILABLE)?;
        if n == 0 {
            break;
        }
        digest.update(&chunk[..n]);
    }
    if !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected) {
        return Err(UNAVAILABLE);
    }
    let mut command = Command::new(image);
    command
        .arg("--record")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if busy()? {
        return Err("busy");
    }
    launch(&mut command).map_err(|_| UNAVAILABLE)
}

/// Success only means the OS created the process. The recorder owns the
/// final cross-process exclusion check before starting its countdown.
pub(crate) fn open() -> Result<(), String> {
    let _single = LAUNCH.try_lock().map_err(|_| "busy")?;
    let exe = std::env::current_exe().map_err(|_| UNAVAILABLE)?;
    launch_checked(
        exe.parent().ok_or(UNAVAILABLE)?,
        option_env!("SOTTO_TAKES_SHA256"),
        recording,
        |command| command.spawn().map(|_| ()),
    )
    .map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, ptr, thread};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn released_mutex_with_an_open_result_window_is_idle() {
        // SAFETY: this private unnamed mutex is unrelated to the actual recorder.
        let handle = unsafe { CreateMutexW(ptr::null(), 1, ptr::null()) };
        assert_ne!(handle, 0);
        // SAFETY: transfer the only handle, and release on the creating thread.
        let mutex = unsafe { OwnedHandle::from_raw_handle(handle as _) };
        thread::scope(|scope| {
            assert_eq!(
                scope.spawn(|| owned_elsewhere(&mutex)).join().unwrap(),
                Ok(true)
            );
            // SAFETY: this thread still owns the live mutex.
            assert_ne!(unsafe { ReleaseMutex(handle) }, 0);
            assert_eq!(
                scope.spawn(|| owned_elsewhere(&mutex)).join().unwrap(),
                Ok(false)
            );
            assert_eq!(owned_elsewhere(&mutex), Ok(false));
        });
    }

    #[test]
    fn missing_marker_bad_image_and_late_contention_never_launch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let never = |_: &mut Command| -> std::io::Result<()> { panic!("unexpected launch") };
        let check = |hash| launch_checked(dir, hash, || Ok(false), never);
        fs::write(dir.join(IMAGE), b"abc").unwrap();
        assert_eq!(check(Some(HASH)), Err(UNAVAILABLE));
        fs::write(dir.join("portable.flag"), b"").unwrap();
        assert_eq!(check(None), Err(UNAVAILABLE));
        assert_eq!(check(Some("bad")), Err(UNAVAILABLE));
        let mut calls = 0;
        assert_eq!(
            launch_checked(
                dir,
                Some(HASH),
                || {
                    calls += 1;
                    Ok(calls == 2)
                },
                never
            ),
            Err("busy")
        );
        assert_eq!(
            launch_checked(dir, Some(HASH), || Err(UNAVAILABLE), never),
            Err(UNAVAILABLE)
        );
        fs::write(dir.join(IMAGE), b"abcd").unwrap();
        assert_eq!(check(Some(HASH)), Err(UNAVAILABLE));
    }

    #[test]
    fn verified_sibling_only_and_no_retry_on_failure() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let image = dir.join(IMAGE);
        fs::write(&image, b"abc").unwrap();
        fs::write(dir.join("portable.flag"), b"").unwrap();
        let mut calls = 0;
        let result = launch_checked(
            dir,
            Some(&HASH.to_uppercase()),
            || Ok(false),
            |command| {
                calls += 1;
                assert_eq!(command.get_program(), image.as_os_str());
                assert_eq!(command.get_current_dir(), Some(dir));
                assert!(command.get_args().eq([std::ffi::OsStr::new("--record")]));
                assert!(OpenOptions::new().write(true).open(&image).is_err());
                Err(std::io::Error::other("synthetic refusal"))
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(result, Err(UNAVAILABLE));
    }
}
