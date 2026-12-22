//! A small one-line text window, for links, names and keys.
use crate::app;
use crate::gfx::wide;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::Controls::{DRAWITEMSTRUCT, EM_SETSEL},
    UI::Input::KeyboardAndMouse::*,
    UI::WindowsAndMessaging::*,
};

const OK: usize = 1;
const CANCEL: usize = 2;
const EDIT: usize = 10;
const PROMPT: usize = 11;

/// What the window writes before it closes.
struct Ask {
    text: Vec<u16>,
    ok: bool,
    brush: HBRUSH, // the dark background, reused by every control
}

fn px(v: i32) -> i32 {
    v * app(|a| a.scale) / 96
}

/// `w` x `h` in the middle of `owner`.
fn centered(owner: RECT, w: i32, h: i32) -> RECT {
    let left = owner.left + (owner.right - owner.left - w) / 2;
    let top = owner.top + (owner.bottom - owner.top - h) / 2;
    RECT { left, top, right: left + w, bottom: top + h }
}

unsafe extern "system" fn ask_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let create = &*(lp as *const CREATESTRUCTW);
                let ask = &mut *(create.lpCreateParams as *mut Ask);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ask as *mut Ask as isize);
                let font = crate::ui::font(app(|a| a.scale), crate::ui::Face::Body); // shared: `ui` keeps and frees it
                ask.brush = CreateSolidBrush(crate::ui::bgr(crate::ui::BAR));
                let child = |class: &str, text: &str, id: usize, style: i32, r: RECT| {
                    let h = CreateWindowExW(
                        0, wide(class).as_ptr(), wide(text).as_ptr(),
                        ((WS_CHILD | WS_VISIBLE | WS_TABSTOP) as i32 | style) as u32,
                        r.left, r.top, r.right - r.left, r.bottom - r.top, hwnd, id as HMENU, null_mut(), null(),
                    );
                    SendMessageW(h, WM_SETFONT, font as usize, 0);
                    h
                };
                let row = |top: i32, height: i32| RECT { left: px(16), top: px(top), right: px(464), bottom: px(top + height) };
                child("STATIC", "", PROMPT, 0, row(16, 20));
                let edit = child("EDIT", "", EDIT, WS_BORDER as i32 | ES_AUTOHSCROLL, row(40, 26));
                let text: Vec<u16> = ask.text.iter().copied().chain([0]).collect();
                SetWindowTextW(edit, text.as_ptr());
                SendMessageW(edit, EM_SETSEL, 0, -1);
                let ok = child("BUTTON", "OK", OK, BS_OWNERDRAW, RECT { left: px(292), top: px(78), right: px(372), bottom: px(110) });
                let cancel = child("BUTTON", "Cancel", CANCEL, BS_OWNERDRAW, RECT { left: px(380), top: px(78), right: px(464), bottom: px(110) });
                crate::ui::track_hover(ok);
                crate::ui::track_hover(cancel);
                SetFocus(edit);
                0
            }
            WM_DRAWITEM => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                crate::ui::draw_dialog_button(item, item.CtlID as usize == OK, app(|a| a.scale));
                1
            }
            WM_COMMAND => {
                match wp & 0xFFFF {
                    // Enter arrives as OK, whichever button the keyboard is on.
                    OK if GetFocus() == GetDlgItem(hwnd, CANCEL as i32) => {
                        DestroyWindow(hwnd);
                    }
                    OK => {
                        let edit = GetDlgItem(hwnd, EDIT as i32);
                        let len = GetWindowTextLengthW(edit).max(0) as usize;
                        let mut text = vec![0u16; len + 1];
                        GetWindowTextW(edit, text.as_mut_ptr(), text.len() as i32);
                        text.truncate(len);
                        let ask = &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Ask);
                        ask.text = text;
                        ask.ok = true;
                        DestroyWindow(hwnd);
                    }
                    CANCEL => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_ERASEBKGND => {
                let ask = &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Ask);
                let mut r: RECT = zeroed();
                GetClientRect(hwnd, &mut r);
                FillRect(wp as HDC, &r, ask.brush);
                1
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
                let ask = &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Ask);
                SetTextColor(wp as HDC, crate::ui::bgr(crate::ui::TEXT));
                SetBkColor(wp as HDC, crate::ui::bgr(crate::ui::BAR));
                ask.brush as LRESULT
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Ask for one line of text. None if cancelled. Enter is OK, Esc is Cancel.
pub fn ask_text(title: &str, prompt: &str, current: &str) -> Option<String> {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("ScreenRustAsk");
        let mut info: WNDCLASSW = zeroed();
        if GetClassInfoW(instance, class.as_ptr(), &mut info) == 0 {
            let mut made: WNDCLASSW = zeroed();
            made.lpfnWndProc = Some(ask_proc);
            made.hInstance = instance;
            made.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            made.lpszClassName = class.as_ptr();
            RegisterClassW(&made);
        }
        let owner = app(|a| a.main);
        let mut at: RECT = zeroed();
        GetWindowRect(owner, &mut at);
        // The sizes are for the inside; the title bar and frame come on top.
        let mut all = RECT { left: 0, top: 0, right: px(480), bottom: px(126) };
        AdjustWindowRectEx(&mut all, WS_POPUP | WS_CAPTION | WS_SYSMENU, 0, WS_EX_DLGMODALFRAME);
        let r = centered(at, all.right - all.left, all.bottom - all.top);
        let mut ask = Box::new(Ask { text: current.encode_utf16().collect(), ok: false, brush: null_mut() });
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME, class.as_ptr(), wide(title).as_ptr(), WS_POPUP | WS_CAPTION | WS_SYSMENU,
            r.left, r.top, r.right - r.left, r.bottom - r.top, owner, null_mut(), instance,
            (&raw mut *ask).cast(),
        );
        if hwnd.is_null() {
            return None;
        }
        let prompt = wide(prompt);
        SetWindowTextW(GetDlgItem(hwnd, PROMPT as i32), prompt.as_ptr());
        let dark: BOOL = 1; // the same dark title bar as the main window
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 20, (&raw const dark).cast(), 4);
        ShowWindow(hwnd, SW_SHOW);
        EnableWindow(owner, 0);
        let mut msg: MSG = zeroed();
        while IsWindow(hwnd) != 0 {
            let got = GetMessageW(&mut msg, null_mut(), 0, 0);
            if got <= 0 {
                if got == 0 {
                    PostQuitMessage(msg.wParam as i32); // not ours to swallow
                }
                break;
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        EnableWindow(owner, 1);
        SetForegroundWindow(owner);
        SetFocus(owner); // back where it was opened from
        if !ask.brush.is_null() {
            DeleteObject(ask.brush as HGDIOBJ);
        }
        ask.ok.then(|| String::from_utf16_lossy(&ask.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_centered_on_its_owner() {
        let owner = RECT { left: 100, top: 50, right: 900, bottom: 650 };
        let r = centered(owner, 480, 130);
        assert_eq!((r.left, r.top), (260, 285));
        assert_eq!((r.right - r.left, r.bottom - r.top), (480, 130));
    }
}
