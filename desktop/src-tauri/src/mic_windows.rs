mod mic_events;
mod mic_keys;
#[allow(dead_code)]
mod skydive_audio;
#[allow(dead_code)]
mod skydive_panel;
#[allow(dead_code)]
mod skydive_watch;

use mic_events::{
    creation_time, own, raw, sibling, signal, wait, Channel, APP, HELPER, TIMEOUT_MS, VERSION,
};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, OwnedHandle},
    },
    sync::OnceLock,
    thread,
};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, ReleaseMutex,
        WaitForMultipleObjects, EVENT_MODIFY_STATE, INFINITE, MUTEX_MODIFY_STATE,
        PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        SYNCHRONIZATION_SYNCHRONIZE,
    },
    UI::Shell::IsUserAnAdmin,
};

// windows-sys 0.52 gates this under Win32_System_RemoteDesktop.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
}

struct Invitation {
    pid: u32,
    born: u64,
    handles: [HANDLE; 7],
}

fn parse(args: &[String]) -> Option<Invitation> {
    if args.len() != 10
        || args[0] != VERSION
        || !args[1..]
            .iter()
            .all(|arg| !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let pid = args[1].parse().ok()?;
    let born = args[2].parse().ok()?;
    if pid == 0 || born == 0 || pid == std::process::id() {
        return None;
    }
    let mut handles = [0; 7];
    for (i, arg) in args[3..].iter().enumerate() {
        let handle: HANDLE = arg.parse().ok()?;
        if handle <= 0 || handle > i32::MAX as HANDLE || handles[..i].contains(&handle) {
            return None;
        }
        handles[i] = handle;
    }
    Some(Invitation { pid, born, handles })
}

fn verified_parent(invite: &Invitation) -> Result<OwnedHandle, ()> {
    let expected = sibling(HELPER, APP)?;
    let mut image = vec![0u16; 32768];
    let mut length = image.len() as u32;
    let (mut ours, mut theirs) = (0, 0);
    // SAFETY: process queries write only to the supplied local buffers. Hold
    // this exact process object for duplication and for the lifetime watch.
    unsafe {
        let parent = own(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE,
            0,
            invite.pid,
        ))?;
        if creation_time(raw(&parent))? != invite.born
            || ProcessIdToSessionId(std::process::id(), &mut ours) == 0
            || ProcessIdToSessionId(invite.pid, &mut theirs) == 0
            || ours != theirs
            || QueryFullProcessImageNameW(raw(&parent), 0, image.as_mut_ptr(), &mut length) == 0
            || !OsString::from_wide(&image[..length as usize])
                .eq_ignore_ascii_case(expected.as_os_str())
            || wait([&parent], 0) != WAIT_TIMEOUT
        {
            return Err(());
        }
        Ok(parent)
    }
}

struct Peer {
    parent: OwnedHandle,
    channel: Channel,
}

impl Peer {
    fn attach(invite: Invitation) -> Result<Self, ()> {
        let parent = verified_parent(&invite)?;
        let duplicate = |source, access| {
            let mut copy = 0;
            // SAFETY: only import non-inheritable handles from the verified
            // parent into this process. Never export a privileged handle.
            unsafe {
                if DuplicateHandle(
                    raw(&parent),
                    source,
                    GetCurrentProcess(),
                    &mut copy,
                    access,
                    0,
                    0,
                ) == 0
                {
                    return Err(());
                }
                own(copy)
            }
        };
        let [stop, request, ready, success, refused, deadline, lifetime] = invite.handles;
        let channel = Channel {
            stop: duplicate(stop, SYNCHRONIZATION_SYNCHRONIZE)?,
            request: duplicate(request, SYNCHRONIZATION_SYNCHRONIZE)?,
            ready: duplicate(ready, EVENT_MODIFY_STATE)?,
            success: duplicate(success, EVENT_MODIFY_STATE)?,
            refused: duplicate(refused, EVENT_MODIFY_STATE)?,
            deadline: duplicate(deadline, SYNCHRONIZATION_SYNCHRONIZE)?,
            lifetime: duplicate(lifetime, SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE)?,
        };
        Ok(Self { parent, channel })
    }

    fn serve(&self) {
        let c = &self.channel;
        if wait([&self.parent, &c.stop, &c.lifetime], 0) != WAIT_OBJECT_0 + 2 {
            return;
        }
        // The first auto-reset pulse is only an acknowledgement. Never enter
        // the activation loop if the initiating connection has gone away.
        if signal(&c.ready)
            && wait([&self.parent, &c.stop, &c.request], 5000) == WAIT_OBJECT_0 + 2
            && signal(&c.ready)
        {
            while wait([&self.parent, &c.stop, &c.request], INFINITE) == WAIT_OBJECT_0 + 2 {
                if !self.dispatch() {
                    break;
                }
            }
        }
        // SAFETY: only this main thread acquired the lifetime mutex.
        unsafe {
            ReleaseMutex(raw(&c.lifetime));
        }
    }

    fn dispatch(&self) -> bool {
        if !request_current() {
            return false;
        }
        let Ok(worker) =
            thread::Builder::new().spawn(|| request_current() && crate::mic_keys::activate_once())
        else {
            return false;
        };
        let c = &self.channel;
        let objects = [
            raw(&self.parent),
            raw(&c.stop),
            raw(&c.deadline),
            worker.as_raw_handle() as HANDLE,
        ];
        // SAFETY: all handles stay open, including the JoinHandle, during the
        // bounded wait. Cancellation and expiry take precedence over completion.
        let result = unsafe { WaitForMultipleObjects(4, objects.as_ptr(), 0, TIMEOUT_MS) };
        if result != WAIT_OBJECT_0 + 3 {
            // Do not detach a still-running activation and accept another request.
            // Terminate only this standalone helper, including its worker.
            std::process::exit(1);
        }
        let Ok(accepted) = worker.join() else {
            return false;
        };
        request_current() && signal(if accepted { &c.success } else { &c.refused })
    }
}

static PEER: OnceLock<Peer> = OnceLock::new();

/// Also available for a final gate immediately before the panel sends input.
pub(crate) fn request_current() -> bool {
    PEER.get().is_some_and(|peer| {
        wait(
            [&peer.parent, &peer.channel.stop, &peer.channel.deadline],
            0,
        ) == WAIT_TIMEOUT
    })
}

fn main() {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .take(11)
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
    else {
        return;
    };
    let Some(invite) = parse(&args) else { return };
    // SAFETY: check the current token only. Never request elevation here.
    if unsafe { IsUserAnAdmin() } == 0 {
        return;
    }
    let Ok(peer) = Peer::attach(invite) else {
        return;
    };
    if PEER.set(peer).is_ok() {
        if let Some(peer) = PEER.get() {
            peer.serve();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_extra_fields_handles_and_commands() {
        let mut args: Vec<_> = [VERSION, "1", "123", "4", "8", "12", "16", "20", "24", "28"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(parse(&args).is_some());
        args.push("extra".into());
        assert!(parse(&args).is_none());
        args.pop();
        for invalid in ["0", "-1", "4", "open", "16,32"] {
            args[9] = invalid.into();
            assert!(parse(&args).is_none());
        }
    }
}
