//! The "clip saved" popup: on top of the game, never takes focus, never appears in recordings.
use crate::{gfx::wide, ui};
use std::cell::RefCell;
use std::{mem::zeroed, ptr::null, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, Media::Audio::*, System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const CLASS: &str = "ScreenRustPopup";
/// Windows 10 2004+: the window is visible on screen but left out of captures.
const EXCLUDE_FROM_CAPTURE: u32 = 0x11;

thread_local! {
    static TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The clip sound, decoded once from the MP3 kept in the exe.
static CLIP_SOUND: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();

/// Decoding takes a moment, so it is done once, ahead of the first clip.
pub fn load_sound() -> &'static Option<Vec<u8>> {
    CLIP_SOUND.get_or_init(|| crate::media::wav_of(include_bytes!("../assets/clip.mp3")))
}

pub fn play_sound() {
    unsafe {
        match load_sound() {
            Some(wav) => {
                PlaySoundW(wav.as_ptr().cast(), null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
            }
            None => {
                PlaySoundW(wide("SystemAsterisk").as_ptr(), null_mut(), SND_ALIAS | SND_ASYNC);
            }
        }
    }
}

/// Show `text` at the top right of the monitor `over` is on.
pub fn show(over: HWND, text: &str, dpi: i32) {
    TEXT.set(text.to_string());
    let px = |v: i32| v * dpi / 96;
    let (width, height) = (px(360), px(52));
    unsafe {
        let instance = GetModuleHandleW(null());
        let name = wide(CLASS);
        let mut class: WNDCLASSW = zeroed();
        class.lpfnWndProc = Some(proc);
        class.hInstance = instance;
        class.lpszClassName = name.as_ptr();
        RegisterClassW(&class); // fails harmlessly after the first time
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(over, MONITOR_DEFAULTTOPRIMARY), &mut info);
        let old = FindWindowW(name.as_ptr(), null());
        if !old.is_null() {
            DestroyWindow(old);
        }
        let popup = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            name.as_ptr(), null(), WS_POPUP,
            info.rcWork.right - width - px(16), info.rcWork.top + px(16), width, height,
            null_mut(), null_mut(), instance, null(),
        );
        SetLayeredWindowAttributes(popup, 0, 235, LWA_ALPHA);
        SetWindowDisplayAffinity(popup, EXCLUDE_FROM_CAPTURE);
        ShowWindow(popup, SW_SHOWNOACTIVATE);
        SetTimer(popup, 1, 2200, None);
    }
}

/// One per running copy, so two copies never touch each other's label.
fn badge_class() -> String {
    format!("ScreenRustBadge{}", std::process::id())
}

thread_local! {
    static BADGE_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static BADGE_DIM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn hide_badge() {
    unsafe {
        let old = FindWindowW(wide(&badge_class()).as_ptr(), null());
        if !old.is_null() {
            DestroyWindow(old);
        }
    }
}

/// A small label in the top right corner of `over`'s picture, left out of captures.
/// `dim` makes it quiet: see-through, muted words, no accent stripe.
pub fn badge(over: HWND, text: &str, dpi: i32, dim: bool) {
    let px = |v: i32| v * dpi / 96;
    let (width, height) = (px(112), px(20));
    unsafe {
        // The picture's corner, not the window's: the title bar's buttons stay uncovered.
        let mut client: RECT = zeroed();
        GetClientRect(over, &mut client);
        let mut corner = POINT { x: client.right, y: client.top };
        ClientToScreen(over, &mut corner);
        let (x, y) = (corner.x - width - px(8), corner.y + px(8));
        let instance = GetModuleHandleW(null());
        let name = wide(&badge_class());
        let mut class: WNDCLASSW = zeroed();
        class.lpfnWndProc = Some(badge_proc);
        class.hInstance = instance;
        class.lpszClassName = name.as_ptr();
        RegisterClassW(&class);
        let mut badge = FindWindowW(name.as_ptr(), null());
        if badge.is_null() {
            badge = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                name.as_ptr(), null(), WS_POPUP, x, y, width, height, null_mut(), null_mut(), instance, null(),
            );
            SetLayeredWindowAttributes(badge, 0, if dim { 140 } else { 255 }, LWA_ALPHA);
            SetWindowDisplayAffinity(badge, EXCLUDE_FROM_CAPTURE);
            BADGE_TEXT.set(text.to_string());
            BADGE_DIM.set(dim);
            ShowWindow(badge, SW_SHOWNOACTIVATE);
        } else {
            SetWindowPos(badge, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
        }
        if BADGE_TEXT.replace(text.to_string()) != text || BADGE_DIM.replace(dim) != dim {
            InvalidateRect(badge, null(), 0);
        }
    }
}

unsafe extern "system" fn badge_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1, // painted whole below: nothing flashes
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r: RECT = zeroed();
                GetClientRect(hwnd, &mut r);
                let dim = BADGE_DIM.get();
                ui::fill(dc, &r, ui::BAR);
                if !dim {
                    ui::fill(dc, &RECT { right: 3, ..r }, ui::ACCENT);
                }
                let inner = RECT { left: if dim { 0 } else { 3 }, ..r };
                let ink = if dim { ui::MUTED } else { ui::TEXT };
                BADGE_TEXT.with_borrow(|t| ui::small(dc, t, inner, ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE));
                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r: RECT = zeroed();
                GetClientRect(hwnd, &mut r);
                ui::fill(dc, &r, ui::BAR);
                ui::fill(dc, &RECT { right: r.bottom / 8, ..r }, ui::ACCENT);
                let inner = RECT { left: r.bottom / 3, ..r };
                TEXT.with_borrow(|t| ui::text(dc, t, inner, ui::TEXT, DT_LEFT | DT_END_ELLIPSIS));
                EndPaint(hwnd, &ps);
            }
            WM_TIMER => {
                DestroyWindow(hwnd);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_is_click_through_and_left_out_of_captures() {
        badge(unsafe { GetDesktopWindow() }, "Clip 3 min ago", 96, false);
        unsafe {
            let window = FindWindowW(wide(&badge_class()).as_ptr(), null());
            assert!(!window.is_null());
            let mut affinity = 0;
            GetWindowDisplayAffinity(window, &mut affinity);
            assert_eq!(affinity, EXCLUDE_FROM_CAPTURE);
            let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            assert!(style & WS_EX_TRANSPARENT != 0 && style & WS_EX_NOACTIVATE != 0);
        }
        hide_badge();
        assert!(unsafe { FindWindowW(wide(&badge_class()).as_ptr(), null()) }.is_null());
    }
}
