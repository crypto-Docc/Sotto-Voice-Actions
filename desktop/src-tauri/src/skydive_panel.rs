//! Bound the inspection to a visible, unobscured Skydive control strip.
//! No window content is saved, logged, sent across IPC or read as text.
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::Input::KeyboardAndMouse::IsWindowEnabled,
    UI::WindowsAndMessaging::*,
};

#[link(name = "kernel32")]
extern "system" {
    fn GetPackageFamilyName(process: isize, length: *mut u32, family: *mut u16) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn GetDC(hwnd: HWND) -> isize;
    fn ReleaseDC(hwnd: HWND, dc: isize) -> i32;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(src: isize) -> isize;
    fn CreateCompatibleBitmap(dc: isize, w: i32, h: i32) -> isize;
    fn SelectObject(dc: isize, object: isize) -> isize;
    fn BitBlt(
        dest: isize,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        src: isize,
        sx: i32,
        sy: i32,
        rop: u32,
    ) -> i32;
    fn GetPixel(dc: isize, x: i32, y: i32) -> u32;
    fn DeleteObject(obj: isize) -> i32;
    fn DeleteDC(dc: isize) -> i32;
}

pub(crate) struct Physical(isize);
impl Physical {
    pub(crate) fn enter() -> Option<Self> {
        // SAFETY: the documented PER_MONITOR_AWARE_V2 pseudo-handle.
        let old = unsafe { SetThreadDpiAwarenessContext(-4) };
        (old != 0).then_some(Self(old))
    }
}
impl Drop for Physical {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Strip {
    pub(crate) pid: u32,
    pub(crate) hwnd: HWND,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}
impl Strip {
    pub(crate) fn owns(self, x: i32, y: i32) -> bool {
        // SAFETY: these queries do not send input or transfer ownership.
        unsafe {
            let hit = WindowFromPoint(POINT { x, y });
            let mut pid = 0;
            let root = GetAncestor(hit, GA_ROOT);
            hit != 0
                && (root == self.hwnd
                    || (root != 0
                        && GetWindowThreadProcessId(root, &mut pid) != 0
                        && pid == self.pid))
                && GetWindowThreadProcessId(hit, &mut pid) != 0
                && pid == self.pid
        }
    }
}

fn trusted(pid: u32) -> bool {
    // SAFETY: only query the image name and the MSIX package identity.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return false;
        }
        let _process = OwnedHandle::from_raw_handle(handle as _);
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        if QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut n) == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&path[..n as usize]).to_ascii_lowercase();
        if !path.ends_with(r"\app\resources\skydive\skydive.exe") {
            return false;
        }
        let mut family = [0u16; 256];
        let mut n = family.len() as u32;
        let packaged = GetPackageFamilyName(handle, &mut n, family.as_mut_ptr()) == 0
            && n > 0
            && n <= 256
            && String::from_utf16_lossy(&family[..n as usize - 1])
                .eq_ignore_ascii_case("OpenAI.Codex_2p2nqsd0c76g0");
        packaged
            || (path.starts_with(r"c:\program files\windowsapps\openai.codex_")
                && path.ends_with(r"__2p2nqsd0c76g0\app\resources\skydive\skydive.exe"))
    }
}
unsafe extern "system" fn collect(hwnd: HWND, ptr: LPARAM) -> i32 {
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }
    let mut class = [0u16; 80];
    let n = GetClassNameW(hwnd, class.as_mut_ptr(), 80);
    if n <= 0 {
        return 1;
    }
    let class = String::from_utf16_lossy(&class[..n as usize]);
    if !matches!(
        class.as_str(),
        "WinUIDesktopWin32WindowClass" | "OpenAI.Skydive.Overlay"
    ) {
        return 1;
    }
    let mut pid = 0;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if GetWindowThreadProcessId(hwnd, &mut pid) == 0
        || GetWindowRect(hwnd, &mut r) == 0
        || !trusted(pid)
    {
        return 1;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if class != "OpenAI.Skydive.Overlay" || !(245..=850).contains(&w) || !(60..=224).contains(&h) {
        return 1;
    }
    let strip = Strip {
        pid,
        hwnd,
        x: r.left,
        y: r.top,
        width: w,
        height: h,
    };
    (*(ptr as *mut Vec<Strip>)).push(strip);
    1
}
pub(crate) fn visible() -> Option<Strip> {
    let mut windows = Vec::<Strip>::new();
    // SAFETY: EnumWindows calls collect synchronously with this unique vector.
    if unsafe { EnumWindows(Some(collect), &mut windows as *mut _ as isize) } == 0
        || windows.len() != 1
    {
        return None;
    }
    windows.pop()
}

fn patch(strip: Strip, x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    if x < 0 || y < 0 || x + w > strip.width || y + h > strip.height {
        return None;
    }
    let (x, y) = (strip.x + x, strip.y + y);
    if ![
        (x, y),
        (x + w - 1, y),
        (x, y + h - 1),
        (x + w - 1, y + h - 1),
        (x + w / 2, y + h / 2),
    ]
    .into_iter()
    .all(|(a, b)| strip.owns(a, b))
    {
        return None;
    }
    // SAFETY: temporary screen DC, memory DC and bitmap. Never copy a full screen.
    unsafe {
        let screen = GetDC(0);
        if screen == 0 {
            return None;
        }
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let mut pixels = Vec::with_capacity((w * h) as usize);
        if dc != 0 && bmp != 0 {
            let old = SelectObject(dc, bmp);
            if old != 0 && old != -1 {
                if BitBlt(dc, 0, 0, w, h, screen, x, y, 0x40CC0020) != 0 {
                    for j in 0..h {
                        for i in 0..w {
                            let c = GetPixel(dc, i, j);
                            if c != u32::MAX {
                                pixels.push(
                                    (((c >> 16) & 255) + 2 * ((c >> 8) & 255) + (c & 255)) as u16
                                        / 4,
                                );
                            }
                        }
                    }
                }
                SelectObject(dc, old);
            }
        }
        if bmp != 0 {
            DeleteObject(bmp);
        }
        if dc != 0 {
            DeleteDC(dc);
        }
        ReleaseDC(0, screen);
        (pixels.len() == (w * h) as usize).then(|| pixels.into_iter().map(|x| x as u8).collect())
    }
}
pub(crate) fn mic_patch(s: Strip) -> Option<Vec<u8>> {
    if (s.width, s.height) == (358, 103) {
        return patch(s, 294, 40, 22, 22);
    }
    None
}

// Measured on the compact 358 x 103 dark Windows overlay. Deliberately reject
// layouts we have not verified rather than scaling or guessing a control.
const OFF_MASK: [u32; 22] = [
    0b0000000000000000000000,
    0b0000000000000000000000,
    0b0000000000011000000000,
    0b0000000001111110000000,
    0b0000000011000011000000,
    0b0000000010000001000000,
    0b0000000010000001000000,
    0b0000000010000001000000,
    0b0000000010000001000000,
    0b0000000010000001000000,
    0b0000000010000001000000,
    0b0000000011000011000000,
    0b0000011001100110011000,
    0b0000001000111100010000,
    0b0000001100000000110000,
    0b0000000111000011100000,
    0b0000000001111110000000,
    0b0000000000011000000000,
    0b0000000000011000000000,
    0b0000000000011000000000,
    0b0000000000000000000000,
    0b0000000000000000000000,
];
pub(crate) fn off_glyph(p: &[u8]) -> bool {
    if p.len() != 484 {
        return false;
    }
    let mut missing = 0;
    let mut extra = 0;
    for (row, &reference) in p.chunks_exact(22).zip(&OFF_MASK) {
        let mask = row.iter().fold(0u32, |a, &v| (a << 1) | u32::from(v > 150));
        missing += (reference & !mask).count_ones();
        extra += (mask & !reference).count_ones();
    }
    missing <= 6 && extra <= 10
}

pub(crate) fn observe() -> crate::skydive_watch::Panel {
    use crate::skydive_watch::Panel;
    let Some(_dpi) = Physical::enter() else {
        return Panel::Missing;
    };
    let Some(s) = visible() else {
        return Panel::Missing;
    };
    if mic_patch(s).is_some_and(|p| off_glyph(&p)) {
        Panel::Off(s.pid)
    } else {
        Panel::Other(s.pid)
    }
}

pub(crate) fn focus_for(s: Strip) -> Option<(HWND, HWND)> {
    // SAFETY: synchronous reads only. Don't raise, attach to, or redirect focus.
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0;
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        let tid = GetWindowThreadProcessId(fg, &mut pid);
        if tid == 0
            || pid != s.pid
            || GetGUIThreadInfo(tid, &mut info) == 0
            || info.hwndActive != fg
            || info.hwndFocus == 0
            || info.hwndCapture != 0
            || info.flags & !GUI_CARETBLINKING != 0
            || GetWindowThreadProcessId(info.hwndFocus, &mut pid) == 0
            || pid != s.pid
            || GetAncestor(info.hwndFocus, GA_ROOT) != fg
            || IsWindowEnabled(fg) == 0
        {
            return None;
        }
        // Skydive routes the overlay through a WinUI host. An onboarding
        // or settings window belonging to the same process must not qualify.
        let hit = WindowFromPoint(POINT {
            x: s.x + 305,
            y: s.y + 51,
        });
        if fg != s.hwnd && (hit == 0 || GetAncestor(hit, GA_ROOT) != fg) {
            return None;
        }
        (GetForegroundWindow() == fg).then_some((fg, info.hwndFocus))
    }
}
pub(crate) fn focused(pid: u32) -> bool {
    let Some(_dpi) = Physical::enter() else {
        return false;
    };
    visible().is_some_and(|s| s.pid == pid && focus_for(s).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_verified_mic_not_a_stop_square_blank_or_text() {
        let fixture = OFF_MASK
            .iter()
            .flat_map(|m| {
                (0..22)
                    .rev()
                    .map(move |bit| if m & (1 << bit) != 0 { 220 } else { 35 })
            })
            .collect::<Vec<_>>();
        assert!(off_glyph(&fixture));
        assert!(!off_glyph(&fixture[..483]));
        assert!(!off_glyph(&[32; 484]));
        assert!(!off_glyph(&[242; 484]));
        let mut stop = vec![248; 484];
        for j in 5..17 {
            stop[j * 22 + 5..j * 22 + 17].fill(45);
        }
        assert!(!off_glyph(&stop));
        let mut shifted = fixture.clone();
        shifted.rotate_left(3);
        assert!(!off_glyph(&shifted));
    }
}
