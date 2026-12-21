//! One validated command on a private MTA. No media keys, player launch or persistent state.
#![cfg(windows)]

use std::ptr::null;
use windows::core::{Interface, Owned, HRESULT, PWSTR};
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as MediaManager;
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, S_OK, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionStateActive, AudioSessionStateExpired,
    AudioSessionStateInactive, Endpoints::IAudioEndpointVolume, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

type Outcome<T> = Result<T, &'static str>;
const FAMILY: &str = "A025C540.Yandex.Music_vfvw9svesycw6";
const APP: &str = "A025C540.Yandex.Music_vfvw9svesycw6!App";
const SHARED: HRESULT = HRESULT(0x0889_000d); // AUDCLNT_S_NO_SINGLE_PROCESS

#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    Mute(bool),
    Level(u8),
    Shift(i8),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Command {
    Next,
    Previous,
    Pause,
    Play,
    Mixer(Change),
    Computer(Change),
}

fn parse(action: &str, step: u8, level: Option<u8>) -> Outcome<Command> {
    use Change::*;
    use Command::*;
    if !(1..=20).contains(&step) {
        return Err("unsupported");
    }
    let step = step as i8;
    Ok(match action {
        "next" => Next,
        "previous" => Previous,
        "pause" => Pause,
        "play" => Play,
        "quieter" => Mixer(Shift(-step)),
        "louder" => Mixer(Shift(step)),
        "mute" => Mixer(Mute(true)),
        "unmute" => Mixer(Mute(false)),
        "level" => Mixer(Level(level.filter(|&n| n <= 100).ok_or("unsupported")?)),
        "pc_quieter" => Computer(Shift(-step)),
        "pc_louder" => Computer(Shift(step)),
        "pc_mute" => Computer(Mute(true)),
        "pc_unmute" => Computer(Mute(false)),
        _ => return Err("unsupported"),
    })
}

fn shifted(current: f32, points: i8) -> Outcome<f32> {
    if !(0.0..=1.0).contains(&current) {
        return Err("failed");
    }
    Ok((current + f32::from(points) / 100.0).clamp(0.0, 1.0))
}

fn needs_fallback(change: Change, current: f32, enabled: bool) -> bool {
    enabled && matches!(change, Change::Shift(n) if n > 0) && current == 1.0
}

fn select<T>(slot: &mut Option<T>, candidate: T) -> Outcome<()> {
    if slot.is_some() {
        return Err("ambiguous");
    }
    *slot = Some(candidate);
    Ok(())
}

fn is_player(id: &str) -> bool {
    id.eq_ignore_ascii_case(APP)
}

fn transport(command: Command, allowed: &impl Fn() -> bool) -> Outcome<bool> {
    let manager = MediaManager::RequestAsync()
        .and_then(|request| request.get())
        .map_err(|_| "unavailable")?;
    let sessions = manager.GetSessions().map_err(|_| "unavailable")?;
    let mut target = None;
    for index in 0..sessions.Size().map_err(|_| "failed")? {
        let session = sessions.GetAt(index).map_err(|_| "failed")?;
        let id = session.SourceAppUserModelId().map_err(|_| "failed")?;
        if is_player(&id.to_string_lossy()) {
            select(&mut target, session)?;
        }
    }
    let player = target.ok_or("unavailable")?;
    let controls = player
        .GetPlaybackInfo()
        .and_then(|p| p.Controls())
        .map_err(|_| "failed")?;
    let supported = match command {
        Command::Next => controls.IsNextEnabled(),
        Command::Previous => controls.IsPreviousEnabled(),
        Command::Pause => controls.IsPauseEnabled(),
        Command::Play => controls.IsPlayEnabled(),
        _ => return Err("unsupported"),
    }
    .map_err(|_| "failed")?;
    if !supported {
        return Err("unsupported");
    }
    let id = player.SourceAppUserModelId().map_err(|_| "unavailable")?;
    if !is_player(&id.to_string_lossy()) {
        return Err("ambiguous");
    }
    if !allowed() {
        return Err("busy");
    }
    let accepted = match command {
        Command::Next => player.TrySkipNextAsync(),
        Command::Previous => player.TrySkipPreviousAsync(),
        Command::Pause => player.TryPauseAsync(),
        Command::Play => player.TryPlayAsync(),
        _ => return Err("unsupported"),
    }
    .and_then(|request| request.get())
    .map_err(|_| "failed")?;
    accepted.then_some(false).ok_or("failed")
}

// A shared app session can have an opaque "|#%b{GUID}" suffix. It is
// only a candidate; the process image and package must still both match.
fn candidate_id(id: &str) -> bool {
    let Some((endpoint, tail)) = id.rsplit_once('|') else {
        return false;
    };
    let Some((app, group)) = tail.rsplit_once("%b") else {
        return false;
    };
    !endpoint.is_empty()
        && (app == "#" || is_player(app) || app.eq_ignore_ascii_case(FAMILY))
        && group.len() == 38
        && group.bytes().enumerate().all(|(i, b)| match i {
            0 => b == b'{',
            9 | 14 | 19 | 24 => b == b'-',
            37 => b == b'}',
            _ => b.is_ascii_hexdigit(),
        })
}

fn is_owner(image: &str, family: &str) -> bool {
    family.eq_ignore_ascii_case(FAMILY)
        && image
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|exe| exe.eq_ignore_ascii_case("Y.Music.exe"))
}

fn process_result(hr: HRESULT, pid: u32) -> Outcome<(u32, bool)> {
    if hr != S_OK && hr != SHARED {
        return Err("failed");
    }
    if pid == 0 {
        return Err("ambiguous");
    }
    Ok((pid, hr == SHARED))
}

fn process_id(session: &IAudioSessionControl2) -> Outcome<(u32, bool)> {
    // SAFETY: preserve the success code lost by the generated GetProcessId wrapper.
    let mut pid = 0;
    let hr = unsafe { (session.vtable().GetProcessId)(session.as_raw(), &mut pid) };
    process_result(hr, pid)
}

// SAFETY: the caller transfers a string allocated by Core Audio with CoTaskMemAlloc.
unsafe fn read_id(id: PWSTR) -> Outcome<String> {
    if id.is_null() {
        return Err("failed");
    }
    let text = id.to_string();
    CoTaskMemFree(Some(id.0 as *const _));
    text.map_err(|_| "failed")
}

fn verify_owner(pid: u32) -> Option<Owned<HANDLE>> {
    // SAFETY: use one process handle for both queries and keep it until
    // the write. Package lengths include the NUL, image lengths exclude it.
    unsafe {
        let process = Owned::new(
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
            .ok()?,
        );
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        if GetPackageFamilyName(*process, &mut len, Some(PWSTR(name.as_mut_ptr()))) != ERROR_SUCCESS
            || len < 2
            || len as usize > name.len()
        {
            return None;
        }
        let family = String::from_utf16(&name[..len as usize - 1]).ok()?;
        if !family.eq_ignore_ascii_case(FAMILY) {
            return None;
        }
        let mut image = vec![0u16; 32768];
        let mut n = image.len() as u32;
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut n,
        )
        .ok()?;
        let image = String::from_utf16(&image[..n as usize]).ok()?;
        is_owner(&image, &family).then_some(process)
    }
}

struct Mixer {
    device: IMMDevice,
    session: IAudioSessionControl2,
    process: Owned<HANDLE>,
    owner: (u32, bool),
    identifier: String,
}

impl Mixer {
    fn validate(&self) -> Outcome<()> {
        // SAFETY: the process handle is pinned, and the session is the exact
        // object selected during enumeration, never looked up again by PID.
        unsafe {
            let id = read_id(self.session.GetSessionIdentifier().map_err(|_| "failed")?)?;
            let state = self.session.GetState().map_err(|_| "failed")?;
            if id != self.identifier
                || process_id(&self.session)? != self.owner
                || (state != AudioSessionStateActive && state != AudioSessionStateInactive)
                || WaitForSingleObject(*self.process, 0) != WAIT_TIMEOUT
            {
                return Err("ambiguous");
            }
        }
        Ok(())
    }
}

fn mixer(devices: &IMMDeviceEnumerator) -> Outcome<Mixer> {
    // SAFETY: only render endpoints are considered. No volume operation is
    // performed until the entire inventory has a unique, verified match.
    unsafe {
        let outputs = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|_| "unavailable")?;
        let mut selected = None;
        for index in 0..outputs.GetCount().map_err(|_| "failed")? {
            let device = outputs.Item(index).map_err(|_| "failed")?;
            let manager: IAudioSessionManager2 =
                device.Activate(CLSCTX_ALL, None).map_err(|_| "failed")?;
            let sessions = manager.GetSessionEnumerator().map_err(|_| "failed")?;
            let count = sessions.GetCount().map_err(|_| "failed")?;
            if count < 0 {
                return Err("failed");
            }
            for i in 0..count {
                let session = sessions
                    .GetSession(i)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                    .map_err(|_| "failed")?;
                if session.GetState().map_err(|_| "failed")? == AudioSessionStateExpired {
                    continue;
                }
                let identifier = read_id(session.GetSessionIdentifier().map_err(|_| "failed")?)?;
                if !candidate_id(&identifier) {
                    continue;
                }
                let owner = match process_id(&session) {
                    Ok(owner) => owner,
                    Err("ambiguous") => continue, // System audio can have PID zero.
                    Err(e) => return Err(e),
                };
                let Some(process) = verify_owner(owner.0) else {
                    continue;
                };
                let candidate = Mixer {
                    device: device.clone(),
                    session,
                    process,
                    owner,
                    identifier,
                };
                candidate.validate()?;
                select(&mut selected, candidate)?;
            }
        }
        selected.ok_or("unavailable")
    }
}

fn computer(
    devices: &IMMDeviceEnumerator,
    change: Change,
    fallback: Option<&Mixer>,
) -> Outcome<bool> {
    // SAFETY: fallback can only raise the default endpoint on which the
    // selected app is already at full volume. Never unmute as a side effect.
    unsafe {
        let output = devices
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .map_err(|_| "unavailable")?;
        let volume: IAudioEndpointVolume = output
            .Activate(CLSCTX_ALL, None)
            .map_err(|_| "unavailable")?;
        if let Some(target) = fallback {
            let default_id = read_id(output.GetId().map_err(|_| "failed")?)?;
            if default_id != read_id(target.device.GetId().map_err(|_| "failed")?)? {
                return Err("ambiguous");
            }
            target.validate()?;
            let app = target
                .session
                .cast::<ISimpleAudioVolume>()
                .map_err(|_| "unsupported")?;
            if app.GetMasterVolume().map_err(|_| "failed")? != 1.0
                || app.GetMute().map_err(|_| "failed")?.as_bool()
                || volume.GetMute().map_err(|_| "failed")?.as_bool()
            {
                return Err("ambiguous");
            }
        }
        match change {
            Change::Mute(muted) => volume.SetMute(muted, null()).map_err(|_| "failed")?,
            Change::Shift(points) => {
                let before = volume.GetMasterVolumeLevelScalar().map_err(|_| "failed")?;
                let after = shifted(before, points)?;
                if before == after {
                    return Ok(false);
                }
                volume
                    .SetMasterVolumeLevelScalar(after, null())
                    .map_err(|_| "failed")?;
                if fallback.is_some() {
                    let actual = volume.GetMasterVolumeLevelScalar().map_err(|_| "failed")?;
                    return Ok(actual > before);
                }
            }
            Change::Level(_) => return Err("unsupported"),
        }
        Ok(false)
    }
}

fn dispatch(command: Command, fallback: bool, allowed: &impl Fn() -> bool) -> Outcome<bool> {
    let change = match command {
        Command::Mixer(change) | Command::Computer(change) => change,
        _ => return transport(command, allowed),
    };
    // SAFETY: this worker owns its initialized apartment. Every COM object
    // here is dropped before the guard in execute uninitializes it.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|_| "unavailable")?;
        if matches!(command, Command::Computer(_)) {
            if !allowed() {
                return Err("busy");
            }
            return computer(&devices, change, None);
        }
        let target = mixer(&devices)?;
        let volume = target
            .session
            .cast::<ISimpleAudioVolume>()
            .map_err(|_| "unsupported")?;
        target.validate()?;
        if !allowed() {
            return Err("busy");
        }
        let result = match change {
            Change::Mute(muted) => volume.SetMute(muted, null()),
            Change::Level(level) => volume.SetMasterVolume(f32::from(level) / 100.0, null()),
            Change::Shift(points) => {
                let before = volume.GetMasterVolume().map_err(|_| "failed")?;
                if needs_fallback(change, before, fallback) {
                    return computer(&devices, Change::Shift(2), Some(&target));
                }
                let after = shifted(before, points)?;
                if before == after {
                    return Ok(false);
                }
                volume.SetMasterVolume(after, null())
            }
        };
        result.map(|()| false).map_err(|_| "failed")
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful RoInitialize on this thread.
        unsafe { RoUninitialize() }
    }
}

/// True only when the automatic two-point increase changed Windows volume.
pub(crate) fn execute(
    action: &str,
    step: u8,
    fallback: bool,
    level: Option<u8>,
    allowed: impl Fn() -> bool,
) -> Result<bool, &'static str> {
    let command = parse(action, step, level)?;
    // SAFETY: called only from wake_worker, a dedicated thread without a UI apartment.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| "unavailable")?;
    let _apartment = Apartment;
    dispatch(command, fallback, &allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Read-only check with the Windows Store player already playing"]
    fn inspect_player_without_playback_changes() {
        // SAFETY: standalone test runner, no COM objects escape the thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.unwrap();
        let _apartment = Apartment;
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.unwrap();
        let target = mixer(&devices).unwrap();
        target.validate().unwrap();
        let volume = target.session.cast::<ISimpleAudioVolume>().unwrap();
        assert!((0.0..=1.0).contains(&unsafe { volume.GetMasterVolume() }.unwrap()));
        let sessions = MediaManager::RequestAsync()
            .unwrap()
            .get()
            .unwrap()
            .GetSessions()
            .unwrap();
        let mut found = 0;
        for i in 0..sessions.Size().unwrap() {
            let player = sessions.GetAt(i).unwrap();
            if is_player(&player.SourceAppUserModelId().unwrap().to_string_lossy()) {
                found += 1;
                let c = player.GetPlaybackInfo().unwrap().Controls().unwrap();
                println!(
                    "pause={} play={} next={} previous={}",
                    c.IsPauseEnabled().unwrap(),
                    c.IsPlayEnabled().unwrap(),
                    c.IsNextEnabled().unwrap(),
                    c.IsPreviousEnabled().unwrap()
                );
            }
        }
        assert_eq!(found, 1);
        let audio = crate::skydive_audio::inspect_with_pid().map(|s| s.0);
        println!("Skydive capture state: {audio:?}");
        assert!(audio.is_ok());
    }

    #[test]
    fn exact_grammars_keep_mixer_and_system_separate() {
        use Change::*;
        use Command::*;
        for (name, command) in [
            ("next", Next),
            ("previous", Previous),
            ("pause", Pause),
            ("play", Play),
            ("quieter", Mixer(Shift(-10))),
            ("louder", Mixer(Shift(10))),
            ("mute", Mixer(Mute(true))),
            ("unmute", Mixer(Mute(false))),
            ("pc_quieter", Computer(Shift(-10))),
            ("pc_louder", Computer(Shift(10))),
            ("pc_mute", Computer(Mute(true))),
            ("pc_unmute", Computer(Mute(false))),
        ] {
            assert_eq!(parse(name, 10, None), Ok(command));
        }
        for level in [0, 50, 100] {
            assert_eq!(parse("level", 10, Some(level)), Ok(Mixer(Level(level))));
        }
        for invalid in [None, Some(101), Some(255)] {
            assert_eq!(parse("level", 10, invalid), Err("unsupported"));
        }
        for invalid in ["pc_level", "toggle", "pc_next", "", "louder "] {
            assert_eq!(parse(invalid, 10, None), Err("unsupported"));
        }
        for step in [0, 21, 255] {
            assert_eq!(parse("louder", step, None), Err("unsupported"));
        }
    }

    #[test]
    fn only_an_existing_maximum_can_raise_windows() {
        let up = Change::Shift(10);
        assert!(needs_fallback(up, 1.0, true));
        assert!(!needs_fallback(up, 1.0, false));
        for before in [0.0, 0.95, 0.99999] {
            assert!(!needs_fallback(up, before, true));
        }
        for change in [
            Change::Shift(-10),
            Change::Level(100),
            Change::Mute(true),
            Change::Mute(false),
        ] {
            assert!(!needs_fallback(change, 1.0, true));
            assert!(!needs_fallback(change, 0.0, true));
        }
        assert_eq!(shifted(0.95, 10), Ok(1.0));
        assert_eq!(shifted(0.05, -20), Ok(0.0));
        assert_eq!(shifted(0.99, 2), Ok(1.0));
        assert!((shifted(0.4, 2).unwrap() - 0.42).abs() < 0.00001);
        for invalid in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            assert_eq!(shifted(invalid, 2), Err("failed"));
        }
    }

    #[test]
    fn shared_session_requires_a_live_owner_identity_not_an_exe_substring() {
        let group = "{12345678-1234-1234-1234-123456789abc}";
        assert!(candidate_id(&format!("{{endpoint}}.{{device}}|#%b{group}")));
        assert!(candidate_id(&format!("device|{APP}%b{group}")));
        assert!(!candidate_id(&format!("device|other%b{group}")));
        assert!(!candidate_id(&format!("device|{APP}.other%b{group}")));
        assert!(!candidate_id("device|#%b{}"));
        assert_eq!(process_result(S_OK, 7), Ok((7, false)));
        assert_eq!(process_result(SHARED, 7), Ok((7, true)));
        assert_eq!(process_result(SHARED, 0), Err("ambiguous"));
        assert_eq!(process_result(S_OK, 0), Err("ambiguous"));
        assert_eq!(process_result(HRESULT(1), 7), Err("failed"));
        assert_eq!(process_result(HRESULT(-1), 7), Err("failed"));
        assert!(is_owner(r"C:\App\Y.Music.exe", FAMILY));
        assert!(!is_owner(r"C:\App\Y.Music.exe", "Other.Publisher"));
        assert!(!is_owner(r"C:\App\Y.Music.exe\helper.exe", FAMILY));
        assert!(!is_owner(r"C:\App\NotY.Music.exe", FAMILY));
    }

    #[test]
    fn exact_media_id_and_unique_match_are_required() {
        assert!(is_player(APP));
        for other in [
            FAMILY,
            "Y.Music.exe",
            "Yandex Music",
            "A025C540.Yandex.Music_vfvw9svesycw6!Other",
        ] {
            assert!(!is_player(other));
        }
        let mut selected = None;
        assert_eq!(select(&mut selected, 1), Ok(()));
        assert_eq!(select(&mut selected, 2), Err("ambiguous"));
        assert_eq!(selected, Some(1));
    }
}
