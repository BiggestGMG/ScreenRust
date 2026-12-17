//! The notification-area icon and the "snip taken" notification.
use crate::gfx::wide;
use std::mem::zeroed;
use windows_sys::Win32::{Foundation::HWND, UI::Shell::*, UI::WindowsAndMessaging::*};

/// Mouse and notification events from the icon arrive as this message.
pub const WM_TRAY: u32 = WM_APP + 2;

fn data(window: HWND) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { zeroed() };
    d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = window;
    d.uID = 1;
    d
}

fn set<const N: usize>(field: &mut [u16; N], text: &str) {
    let text = wide(text);
    let n = text.len().min(N);
    field[..n].copy_from_slice(&text[..n]);
    field[N - 1] = 0;
}

pub fn show(window: HWND, on: bool) {
    let mut d = data(window);
    unsafe {
        if !on {
            Shell_NotifyIconW(NIM_DELETE, &d);
            return;
        }
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = crate::app_icon();
        set(&mut d.szTip, "ScreenRust");
        Shell_NotifyIconW(NIM_ADD, &d); // fails harmlessly if already there
    }
}

pub fn notify(window: HWND, text: &str) {
    show(window, true);
    let mut d = data(window);
    d.uFlags = NIF_INFO;
    set(&mut d.szInfoTitle, "ScreenRust");
    set(&mut d.szInfo, text);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
}
