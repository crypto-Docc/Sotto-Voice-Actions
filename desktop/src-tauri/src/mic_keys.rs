//! Only linked into the explicitly approved companion, never the desktop app.
use crate::{
    request_current,
    skydive_panel::{self as panel, Strip},
};
use std::time::{Duration, Instant};
use windows_sys::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::*};

type Audio = Result<(&'static str, Option<u32>), &'static str>;
fn quiet(pid: u32, audio: Audio) -> bool {
    match audio {
        Ok(("idle", None)) => pid != 0,
        Ok(("inactive", Some(p))) => p == pid && pid != 0,
        _ => false,
    }
}
fn untouched() -> bool {
    // Avoid combining any pressed key or mouse button with the chord.
    (1..=254).all(|key| unsafe { GetAsyncKeyState(key) >= 0 })
}
fn snapshot() -> Option<(Strip, (HWND, HWND))> {
    if !request_current() || !untouched() {
        return None;
    }
    let s = panel::visible()?;
    let focus = panel::focus_for(s)?;
    if !quiet(s.pid, crate::skydive_audio::inspect_with_pid())
        || !panel::off_glyph(&panel::mic_patch(s)?)
        || panel::focus_for(s) != Some(focus)
    {
        return None;
    }
    Some((s, focus))
}

fn chord() -> [INPUT; 4] {
    let key = |vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    [
        key(VK_CONTROL, 0),
        key(VK_D, 0),
        key(VK_D, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ]
}

pub(crate) fn activate_once() -> bool {
    let Some(_dpi) = panel::Physical::enter() else {
        return false;
    };
    let start = Instant::now();
    let Some((strip, focus)) = snapshot() else {
        return false;
    };
    std::thread::sleep(Duration::from_millis(170));
    let keys = chord();
    if snapshot() != Some((strip, focus))
        || start.elapsed() > Duration::from_millis(850)
        || !untouched()
        || !request_current()
        || panel::focus_for(strip) != Some(focus)
    {
        return false;
    }
    // SendInput is not window-addressable. Recheck foreground immediately
    // before this single, contiguous batch. No fallback toggle or mouse click.
    let size = std::mem::size_of::<INPUT>() as i32;
    // SAFETY: fixed arrays have the declared number of fully initialized inputs.
    unsafe {
        let n = SendInput(4, keys.as_ptr(), size);
        if (1..=3).contains(&n) {
            // On partial insertion, release only the keys we left down.
            let release = if n == 2 { &keys[2..] } else { &keys[3..] };
            SendInput(release.len() as u32, release.as_ptr(), size);
        }
        n == 4
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exactly_one_ctrl_d_press_and_release() {
        let input = chord();
        let actual = input.map(|item| {
            assert_eq!(item.r#type, INPUT_KEYBOARD);
            let key = unsafe { item.Anonymous.ki };
            (key.wVk, key.dwFlags)
        });
        assert_eq!(
            actual,
            [
                (VK_CONTROL, 0),
                (VK_D, 0),
                (VK_D, KEYEVENTF_KEYUP),
                (VK_CONTROL, KEYEVENTF_KEYUP)
            ]
        );
    }
    #[test]
    fn audio_must_be_unambiguous_and_match_the_panel() {
        assert!(quiet(9, Ok(("idle", None))));
        assert!(quiet(9, Ok(("inactive", Some(9)))));
        for audio in [
            Err("audio_shared"),
            Ok(("active", Some(9))),
            Ok(("idle", Some(9))),
            Ok(("inactive", None)),
            Ok(("inactive", Some(12))),
        ] {
            assert!(!quiet(9, audio));
        }
    }
}
