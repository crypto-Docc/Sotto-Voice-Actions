//! One explicit UAC request per connection. A trigger cannot launch or reconnect.

#[path = "mic_events.rs"]
mod mic_events;

use mic_events::{
    creation_time, own, raw, sibling, signal, wait, Channel, APP, HELPER, TIMEOUT_MS, VERSION,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::Read,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::OwnedHandle,
    },
    path::Path,
    ptr::null,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::{
    Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    },
    System::Threading::{
        CreateEventW, CreateMutexW, CreateWaitableTimerW, GetCurrentProcess, ReleaseMutex,
        SetWaitableTimer, WaitForSingleObject,
    },
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

pub(crate) struct Session {
    channel: Channel,
    pending: Mutex<()>,
}

fn verify(mut reader: impl Read, expected: &str) -> Result<(), ()> {
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(());
    }
    let mut digest = Sha256::new();
    let mut chunk = [0u8; 16384];
    loop {
        let n = reader.read(&mut chunk).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        digest.update(&chunk[..n]);
    }
    if !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected) {
        return Err(());
    }
    Ok(())
}

fn verified_image(path: &Path) -> Result<File, ()> {
    let expected = option_env!("SOTTO_MIC_SHA256").ok_or(())?;
    // Deny writes and deletion from verification through the helper's handshake.
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| ())?;
    let info = file.metadata().map_err(|_| ())?;
    if !info.is_file() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(());
    }
    verify(&mut file, expected)?;
    Ok(file)
}

fn event(manual: bool) -> Result<OwnedHandle, ()> {
    // SAFETY: unnamed, initially clear, non-inheritable event.
    unsafe { own(CreateEventW(null(), manual as i32, 0, null())) }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn launch(image: &Path, channel: &Channel) -> Result<(), ()> {
    let pid = std::process::id();
    // SAFETY: pseudo-handle is borrowed, never closed.
    let born = creation_time(unsafe { GetCurrentProcess() })?;
    let mut args = format!("{VERSION} {pid} {born}");
    for object in [
        &channel.stop,
        &channel.request,
        &channel.ready,
        &channel.success,
        &channel.refused,
        &channel.deadline,
        &channel.lifetime,
    ] {
        args.push(' ');
        args.push_str(&raw(object).to_string());
    }
    let verb = wide(OsStr::new("runas"));
    let directory = wide(image.parent().ok_or(())?.as_os_str());
    let exe = wide(image.as_os_str());
    let params = wide(OsStr::new(&args));
    // SAFETY: connect runs on a dedicated thread. The fixed verb, verified
    // absolute image path and numeric arguments stay alive through ShellExecuteW.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| ())?;
        let result = ShellExecuteW(
            0,
            verb.as_ptr(),
            exe.as_ptr(),
            params.as_ptr(),
            directory.as_ptr(),
            SW_SHOWNORMAL,
        );
        CoUninitialize();
        if result <= 32 {
            return Err(());
        }
    }
    Ok(())
}

impl Session {
    fn new_channel() -> Result<Self, ()> {
        let channel = Channel {
            stop: event(true)?,
            request: event(false)?,
            ready: event(false)?,
            success: event(false)?,
            refused: event(false)?,
            // SAFETY: private manual-reset timer and initially unowned mutex.
            deadline: unsafe { own(CreateWaitableTimerW(null(), 1, null()))? },
            lifetime: unsafe { own(CreateMutexW(null(), 0, null()))? },
        };
        Ok(Self {
            channel,
            pending: Mutex::new(()),
        })
    }

    pub(crate) fn connect() -> Result<Self, ()> {
        let image = sibling(APP, HELPER)?;
        let _verified = verified_image(&image)?;
        let session = Self::new_channel()?;
        launch(&image, &session.channel)?;
        // Echo the first ready signal before exposing this session. A late
        // helper cannot treat a connection acknowledgement as an activation.
        let c = &session.channel;
        if wait([&c.ready], 5000) != WAIT_OBJECT_0
            || !session.alive()
            || !signal(&c.request)
            || wait([&c.ready], TIMEOUT_MS) != WAIT_OBJECT_0
            || !session.alive()
        {
            return Err(());
        }
        Ok(session)
    }

    pub(crate) fn alive(&self) -> bool {
        let c = &self.channel;
        if wait([&c.stop], 0) != WAIT_TIMEOUT {
            return false;
        }
        // The helper's main thread owns this mutex until exit. A crash abandons
        // it. A successful zero-time acquisition must be balanced on this thread.
        unsafe {
            match WaitForSingleObject(raw(&c.lifetime), 0) {
                WAIT_TIMEOUT => true,
                WAIT_OBJECT_0 | WAIT_ABANDONED => {
                    ReleaseMutex(raw(&c.lifetime));
                    false
                }
                _ => false,
            }
        }
    }

    pub(crate) fn trigger(&self) -> bool {
        let Ok(_pending) = self.pending.try_lock() else {
            return false;
        };
        if !self.alive() {
            return false;
        }
        let c = &self.channel;
        // Absolute FILETIME also expires across suspend. The helper waits on
        // this same timer, with cancellation ordered ahead of any response.
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let due = (now.as_nanos() / 100) as i64
            + 116_444_736_000_000_000
            + i64::from(TIMEOUT_MS) * 10_000;
        // SAFETY: the timer and absolute due time are valid. No APC or wakeup.
        let armed = unsafe { SetWaitableTimer(raw(&c.deadline), &due, 0, None, null(), 0) };
        if armed != 0 && signal(&c.request) {
            match wait([&c.stop, &c.deadline, &c.success, &c.refused], TIMEOUT_MS) {
                2 => return true,
                3 => return false,
                _ => {}
            }
        }
        // Never reuse the channel after a timeout or an ambiguous acknowledgement.
        signal(&c.stop);
        false
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        signal(&self.channel.stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pinned_bytes_are_accepted() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify(&b"abc"[..], &expected.to_uppercase()).is_ok());
        assert!(verify(&b"abcd"[..], expected).is_err());
        assert!(verify(&b"abc"[..], "").is_err());
    }

    #[test]
    fn expired_request_retires_the_channel_even_if_success_arrives_late() {
        let session = Session::new_channel().unwrap();
        let c = &session.channel;
        std::thread::scope(|scope| {
            let peer = scope.spawn(|| {
                assert_eq!(wait([&c.lifetime], 0), WAIT_OBJECT_0);
                assert!(signal(&c.ready));
                assert_eq!(wait([&c.request], 5000), WAIT_OBJECT_0);
                // SAFETY: expire the private timer with a one-tick relative delay.
                assert_ne!(
                    unsafe { SetWaitableTimer(raw(&c.deadline), &-1, 0, None, null(), 0) },
                    0
                );
                assert_eq!(wait([&c.stop], 5000), WAIT_OBJECT_0);
                assert!(signal(&c.success));
                // SAFETY: this thread owns the private lifetime mutex.
                assert_ne!(unsafe { ReleaseMutex(raw(&c.lifetime)) }, 0);
            });
            assert_eq!(wait([&c.ready], 5000), WAIT_OBJECT_0);
            assert!(!session.trigger());
            peer.join().unwrap();
            assert_eq!(wait([&c.stop], 0), WAIT_OBJECT_0);
            assert!(!session.alive());
            assert!(!session.trigger());
            assert_eq!(wait([&c.request], 0), WAIT_TIMEOUT);
        });
    }
}
