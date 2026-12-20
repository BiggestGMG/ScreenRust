//! A themed message window, so every error and question looks like ScreenRust.
use crate::app;
use crate::gfx::wide;
use crate::ui;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Dwm::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::Input::KeyboardAndMouse::*,
    UI::WindowsAndMessaging::*,
};

const OK: usize = 22; // away from IDOK and IDCANCEL, which Esc sends
const YES: usize = 20;
const NO: usize = 21;
const TEXT: usize = 10;
const HEADING: usize = 11;

/// What the window reads and writes.
struct Ask {
    heading: &'static str,
    body: Vec<u16>,
    yes_no: bool,
    answer: i32,
    font: HFONT,
    bold: HFONT,
    brush: HBRUSH,
}

fn px(v: i32) -> i32 {
    v * app(|a| a.scale) / 96
}

/// `w` x `h` in the middle of `owner`.
pub fn centered(owner: RECT, w: i32, h: i32) -> RECT {
    let left = owner.left + (owner.right - owner.left - w) / 2;
    let top = owner.top + (owner.bottom - owner.top - h) / 2;
    RECT { left, top, right: left + w, bottom: top + h }
}

unsafe extern "system" fn ask_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let state = || &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Ask);
        match msg {
            WM_CREATE => {
                let create = &*(lp as *const CREATESTRUCTW);
                let ask = &mut *(create.lpCreateParams as *mut Ask);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ask as *mut Ask as isize);
                ask.font = ui::font(app(|a| a.scale), false);
                ask.bold = ui::font(app(|a| a.scale), true);
                ask.brush = CreateSolidBrush(ui::bgr(ui::BAR));
                let mut client: RECT = zeroed();
                GetClientRect(hwnd, &mut client);
                let (w, h) = (client.right, client.bottom);
                let child = |class: &str, text: &[u16], id: usize, style: u32, r: RECT| {
                    let hwnd_child = CreateWindowExW(
                        0, wide(class).as_ptr(), text.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                        r.left, r.top, r.right - r.left, r.bottom - r.top, hwnd, id as HMENU, null_mut(), null(),
                    );
                    SendMessageW(hwnd_child, WM_SETFONT, ask.font as usize, 0);
                    hwnd_child
                };
                let mut heading: Vec<u16> = ask.heading.encode_utf16().collect();
                heading.push(0);
                let head = child("STATIC", &heading, HEADING, 0, RECT { left: px(18), top: px(16), right: w - px(18), bottom: px(40) });
                SendMessageW(head, WM_SETFONT, ask.bold as usize, 0);
                child(
                    "EDIT", &ask.body, TEXT,
                    WS_BORDER | WS_VSCROLL | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
                    RECT { left: px(18), top: px(46), right: w - px(18), bottom: h - px(52) },
                );
                let button = |text: &str, id: usize, style: i32, right: i32| {
                    let mut text: Vec<u16> = text.encode_utf16().collect();
                    text.push(0);
                    child(
                        "BUTTON", &text, id, style as u32,
                        RECT { left: right - px(96), top: h - px(40), right, bottom: h - px(10) },
                    )
                };
                if ask.yes_no {
                    button("No", NO, BS_PUSHBUTTON, w - px(18));
                    let yes = button("Yes", YES, BS_DEFPUSHBUTTON, w - px(18) - px(104));
                    SetFocus(yes);
                } else {
                    let ok = button("OK", OK, BS_DEFPUSHBUTTON, w - px(18));
                    SetFocus(ok);
                }
                0
            }
            WM_COMMAND => {
                let id = wp & 0xFFFF;
                let yes_no = state().yes_no;
                state().answer = match id {
                    YES => IDYES,
                    NO => IDNO,
                    // Esc: No for a question, otherwise the same as OK.
                    2 if yes_no => IDNO,
                    _ => IDOK,
                };
                DestroyWindow(hwnd);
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
                let color = if lp as HWND == GetDlgItem(hwnd, HEADING as i32) { ui::ACCENT } else { ui::TEXT };
                SetTextColor(wp as HDC, ui::bgr(color));
                SetBkColor(wp as HDC, ui::bgr(ui::BAR));
                ask.brush as LRESULT
            }
            WM_CLOSE => {
                let ask = state();
                ask.answer = if ask.yes_no { IDNO } else { IDOK };
                DestroyWindow(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// A message in ScreenRust's own colors. Returns IDOK, IDYES or IDNO, as `message` always did.
pub fn message(text: &str, flags: u32) -> i32 {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("ScreenRustDialog");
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
        // About 70 characters a line, and a scroll bar for the rest.
        let lines: i32 = text.lines().map(|l| (l.chars().count() as i32 / 70) + 1).sum::<i32>().max(1);
        let body = (lines * 20).clamp(40, 280);
        let (w, h) = (px(560), px(110 + body));
        let r = centered(at, w.min(at.right - at.left - px(40)), h.min(at.bottom - at.top - px(40)));
        let heading = if flags & MB_ICONERROR != 0 {
            "Error"
        } else if flags & MB_ICONWARNING != 0 {
            "Warning"
        } else if flags & MB_ICONQUESTION != 0 {
            "Question"
        } else {
            "ScreenRust"
        };
        let mut body_text: Vec<u16> = text.encode_utf16().collect();
        body_text.push(0);
        let mut ask = Box::new(Ask {
            heading,
            body: body_text,
            yes_no: flags & 0xF == MB_YESNO,
            answer: 0,
            font: null_mut(),
            bold: null_mut(),
            brush: null_mut(),
        });
        let title = wide("ScreenRust");
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME, class.as_ptr(), title.as_ptr(), WS_POPUP | WS_CAPTION | WS_SYSMENU,
            r.left, r.top, r.right - r.left, r.bottom - r.top, owner, null_mut(), instance,
            (&raw mut *ask).cast(),
        );
        if hwnd.is_null() {
            return if ask.yes_no { IDNO } else { IDOK };
        }
        // The same dark title bar as the main window.
        let dark: BOOL = 1;
        DwmSetWindowAttribute(hwnd, 20, (&raw const dark).cast(), 4);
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
        SetFocus(owner);
        if !ask.font.is_null() {
            DeleteObject(ask.font as HGDIOBJ);
        }
        if !ask.bold.is_null() {
            DeleteObject(ask.bold as HGDIOBJ);
        }
        if !ask.brush.is_null() {
            DeleteObject(ask.brush as HGDIOBJ);
        }
        if ask.answer == 0 { if ask.yes_no { IDNO } else { IDOK } } else { ask.answer }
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
