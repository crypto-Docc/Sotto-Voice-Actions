//! One capture-session inventory per blocking call. No audio client or mute inference.
#![cfg(windows)]

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::core::{Interface, HRESULT};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_OK};
use windows::Win32::Media::Audio::{
    eCapture, AudioSessionState, AudioSessionStateActive, AudioSessionStateExpired,
    AudioSessionStateInactive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

// AUDCLNT_SUCCESS(0x00d). The generated GetProcessId wrapper discards success codes.
const AUDCLNT_S_NO_SINGLE_PROCESS: HRESULT = HRESULT(0x0889_000d);

// None means a shared session. S_OK with PID zero is a different case:
// Windows did not supply an identifiable owner.
fn unique_pid(hr: HRESULT, pid: u32) -> Result<Option<u32>, &'static str> {
    if hr == S_OK {
        Ok(Some(pid))
    } else if hr == AUDCLNT_S_NO_SINGLE_PROCESS {
        Ok(None)
    } else {
        Err("audio_read")
    }
}

fn read_pid(control: &IAudioSessionControl2) -> Result<Option<u32>, &'static str> {
    let mut pid = 0;
    // SAFETY: this is the control's own typed vtable and a writable DWORD.
    let hr = unsafe { (control.vtable().GetProcessId)(control.as_raw(), &mut pid) };
    unique_pid(hr, pid)
}

fn is_skydive(path: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("Skydive.exe"))
}

enum Owner {
    Shared,
    Unavailable,
    Other,
    Skydive(u32),
}

fn resolve_owner(pid: u32, handles: &mut Vec<OwnedHandle>) -> Option<Owner> {
    if pid == 0 {
        return None;
    }
    // SAFETY: request only image lookup and a zero-time liveness check. Transfer
    // each successful OpenProcess handle exactly once and keep it through the scan.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if raw == 0 {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw as _) };
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: raw is still owned above and len counts writable UTF-16 units.
    if unsafe { QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut len) } == 0 || len == 0 {
        return None;
    }
    let image = String::from_utf16(&path[..len as usize]).ok()?;
    handles.push(process);
    Some(if is_skydive(&image) {
        Owner::Skydive(pid)
    } else {
        Owner::Other
    })
}

#[derive(Default)]
struct Inventory {
    target_pid: Option<u32>,
    active: bool,
}

impl Inventory {
    fn observe(&mut self, owner: Owner, state: AudioSessionState) -> Result<(), &'static str> {
        if state != AudioSessionStateActive
            && state != AudioSessionStateInactive
            && state != AudioSessionStateExpired
        {
            return Err("audio_read");
        }
        match owner {
            Owner::Other => {}
            _ if state == AudioSessionStateExpired => return Err("audio_expired"),
            Owner::Shared if state == AudioSessionStateActive => return Err("audio_shared"),
            Owner::Unavailable if state == AudioSessionStateActive => return Err("audio_owner"),
            Owner::Skydive(pid) => {
                if self.target_pid.is_some_and(|seen| seen != pid) {
                    return Err("audio_changed");
                }
                self.target_pid = Some(pid);
                self.active |= state == AudioSessionStateActive;
            }
            Owner::Shared | Owner::Unavailable => {}
        }
        Ok(())
    }

    fn snapshot(&self) -> (&'static str, Option<u32>) {
        match self.target_pid {
            Some(pid) if self.active => ("active", Some(pid)),
            Some(pid) => ("inactive", Some(pid)),
            None => ("idle", None),
        }
    }
}

/// # Safety
/// The calling thread must have initialized COM for the entire scan.
unsafe fn scan() -> Result<(&'static str, Option<u32>), &'static str> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
            .map_err(|_| "audio_enumerator")?;
    let devices = enumerator
        .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
        .map_err(|_| "audio_device")?;
    let count = devices.GetCount().map_err(|_| "audio_device")?;
    if count == 0 {
        return Err("audio_device");
    }
    let mut inventory = Inventory::default();
    let mut handles = Vec::new();
    for index in 0..count {
        let device = devices.Item(index).map_err(|_| "audio_device")?;
        let manager: IAudioSessionManager2 = device
            .Activate(CLSCTX_INPROC_SERVER, None)
            .map_err(|_| "audio_device")?;
        let sessions = manager.GetSessionEnumerator().map_err(|_| "audio_read")?;
        let n = sessions.GetCount().map_err(|_| "audio_read")?;
        if n < 0 {
            return Err("audio_read");
        }
        for i in 0..n {
            let control = sessions
                .GetSession(i)
                .map_err(|_| "audio_read")?
                .cast::<IAudioSessionControl2>()
                .map_err(|_| "audio_read")?;
            let pid = read_pid(&control)?;
            let state = control.GetState().map_err(|_| "audio_read")?;
            let owner = match pid {
                None => Owner::Shared,
                Some(id) => resolve_owner(id, &mut handles).unwrap_or(Owner::Unavailable),
            };
            if read_pid(&control)? != pid {
                return Err("audio_changed");
            }
            inventory.observe(owner, state)?;
        }
    }
    // Reject exits during enumeration. Never reuse a PID from an earlier call.
    for process in handles {
        match WaitForSingleObject(process.as_raw_handle() as HANDLE, 0) {
            WAIT_TIMEOUT => {}
            WAIT_OBJECT_0 => return Err("audio_changed"),
            _ => return Err("audio_owner"),
        }
    }
    Ok(inventory.snapshot())
}

struct ComScope;

impl Drop for ComScope {
    fn drop(&mut self) {
        // SAFETY: one matching call on this worker, including S_FALSE.
        unsafe { CoUninitialize() };
    }
}

/// The PID belongs to this observation only. Do not cache it or log it.
pub(crate) fn inspect_with_pid() -> Result<(&'static str, Option<u32>), &'static str> {
    // SAFETY: all COM objects are local to scan and dropped before the guard.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr == RPC_E_CHANGED_MODE {
            return Err("audio_mode");
        }
        if hr.is_err() {
            return Err("audio_com");
        }
        let _com = ComScope;
        scan()
    }
}

/// Return only fixed journal codes. Never expose process details or native errors.
pub(crate) fn inspect_detailed() -> Result<&'static str, &'static str> {
    inspect_with_pid().map(|(status, _)| status)
}

#[allow(
    dead_code,
    reason = "Compatibility with callers that only consume the coarse status"
)]
pub(crate) fn inspect() -> &'static str {
    inspect_detailed().unwrap_or("unknown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
    use Owner::{Other, Shared, Skydive, Unavailable};

    #[test]
    fn sta_worker_reports_audio_mode_before_device_enumeration() {
        std::thread::spawn(|| {
            // SAFETY: the guard balances STA initialization on this child thread.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .expect("initialize STA");
            let _sta = ComScope;
            assert_eq!(inspect_with_pid(), Err("audio_mode"));
            assert_eq!(inspect_detailed(), Err("audio_mode"));
        })
        .join()
        .expect("STA worker");
    }

    fn classify_with_pid(
        rows: impl IntoIterator<Item = (Owner, AudioSessionState)>,
    ) -> Result<(&'static str, Option<u32>), &'static str> {
        let mut inventory = Inventory::default();
        for (owner, state) in rows {
            inventory.observe(owner, state)?;
        }
        Ok(inventory.snapshot())
    }

    fn classify(rows: impl IntoIterator<Item = (Owner, AudioSessionState)>) -> &'static str {
        classify_with_pid(rows)
            .map(|(status, _)| status)
            .unwrap_or("unknown")
    }

    #[test]
    fn only_the_observed_skydive_owner_is_returned() {
        assert_eq!(classify_with_pid([]), Ok(("idle", None)));
        assert_eq!(
            classify_with_pid([
                (Other, AudioSessionStateActive),
                (Shared, AudioSessionStateInactive)
            ]),
            Ok(("idle", None))
        );
        assert_eq!(
            classify_with_pid([
                (Shared, AudioSessionStateInactive),
                (Skydive(42), AudioSessionStateInactive)
            ]),
            Ok(("inactive", Some(42)))
        );
        assert_eq!(
            classify_with_pid([
                (Skydive(7), AudioSessionStateActive),
                (Skydive(7), AudioSessionStateInactive)
            ]),
            Ok(("active", Some(7)))
        );
    }

    #[test]
    fn ambiguous_owner_discards_the_entire_snapshot() {
        for (owner, code) in [
            (Skydive(8), "audio_changed"),
            (Shared, "audio_shared"),
            (Unavailable, "audio_owner"),
        ] {
            assert_eq!(
                classify_with_pid([
                    (Skydive(7), AudioSessionStateActive),
                    (owner, AudioSessionStateActive)
                ]),
                Err(code)
            );
        }
    }

    #[test]
    fn an_unreadable_process_cannot_hide_active_capture() {
        let mut inventory = Inventory::default();
        assert_eq!(
            inventory.observe(Unavailable, AudioSessionStateInactive),
            Ok(())
        );
        assert_eq!(inventory.snapshot(), ("idle", None));
        inventory
            .observe(Skydive(42), AudioSessionStateInactive)
            .unwrap();
        assert_eq!(
            inventory.observe(Unavailable, AudioSessionStateInactive),
            Ok(())
        );
        assert_eq!(inventory.snapshot(), ("inactive", Some(42)));
        assert_eq!(
            inventory.observe(Unavailable, AudioSessionStateActive),
            Err("audio_owner")
        );
        assert_eq!(
            inventory.observe(Unavailable, AudioSessionStateExpired),
            Err("audio_expired")
        );
    }

    #[test]
    fn exact_image_name_only() {
        assert!(is_skydive(r"C:\Apps\SkyDive.EXE"));
        assert!(!is_skydive(r"C:\Skydive.exe\helper.exe"));
        assert!(!is_skydive("NotSkydive.exe"));
        assert!(!is_skydive("openai-skydive-taskbar.exe"));
    }

    #[test]
    fn shared_creator_is_not_the_owner() {
        assert_eq!(unique_pid(S_OK, 42), Ok(Some(42)));
        assert_eq!(unique_pid(S_OK, 0), Ok(Some(0)));
        assert_eq!(unique_pid(AUDCLNT_S_NO_SINGLE_PROCESS, 42), Ok(None));
        assert_eq!(unique_pid(HRESULT(1), 42), Err("audio_read"));
        assert_eq!(unique_pid(HRESULT(-1), 42), Err("audio_read"));
    }

    #[test]
    fn journal_distinguishes_reasons_even_after_a_valid_observation() {
        for (owner, state, code) in [
            (Shared, AudioSessionStateActive, "audio_shared"),
            (Unavailable, AudioSessionStateActive, "audio_owner"),
            (Shared, AudioSessionStateExpired, "audio_expired"),
            (Skydive(1), AudioSessionStateExpired, "audio_expired"),
            (Skydive(2), AudioSessionStateInactive, "audio_changed"),
            (Other, AudioSessionState(99), "audio_read"),
        ] {
            let mut inventory = Inventory::default();
            inventory
                .observe(Skydive(1), AudioSessionStateInactive)
                .unwrap();
            assert_eq!(inventory.observe(owner, state), Err(code));
        }
    }

    #[test]
    fn capture_transitions_with_an_unattributed_inactive_session() {
        for (state, expected) in [
            (AudioSessionStateInactive, "inactive"),
            (AudioSessionStateActive, "active"),
            (AudioSessionStateInactive, "inactive"),
        ] {
            assert_eq!(
                classify([(Shared, AudioSessionStateInactive), (Skydive(42), state)]),
                expected
            );
        }
    }

    #[test]
    fn cold_start_and_other_apps() {
        assert_eq!(classify([]), "idle");
        assert_eq!(classify([(Shared, AudioSessionStateInactive)]), "idle");
        assert_eq!(classify([(Other, AudioSessionStateActive)]), "idle");
    }

    #[test]
    fn multiple_streams_and_restarted_process() {
        assert_eq!(
            classify([
                (Skydive(1), AudioSessionStateActive),
                (Skydive(1), AudioSessionStateInactive)
            ]),
            "active"
        );
        assert_eq!(
            classify([
                (Skydive(1), AudioSessionStateInactive),
                (Skydive(2), AudioSessionStateActive)
            ]),
            "unknown"
        );
        assert_eq!(classify([(Skydive(2), AudioSessionStateActive)]), "active");
    }

    #[test]
    fn uncertainty_cannot_be_hidden_by_another_endpoint() {
        assert_eq!(
            classify([
                (Skydive(42), AudioSessionStateInactive),
                (Shared, AudioSessionStateActive)
            ]),
            "unknown"
        );
        assert_eq!(
            classify([(Skydive(42), AudioSessionStateExpired)]),
            "unknown"
        );
        assert_eq!(classify([(Other, AudioSessionState(99))]), "unknown");
    }
}
