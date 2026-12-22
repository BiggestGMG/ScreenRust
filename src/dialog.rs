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
    UI::Controls::DRAWITEMSTRUCT,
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
    scrolls: bool,
    answer: i32,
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
                // Shared fonts: `ui` keeps and frees them.
                let (font, title) = (ui::font(app(|a| a.scale), ui::Face::Body), ui::font(app(|a| a.scale), ui::Face::Title));
                ask.brush = CreateSolidBrush(ui::bgr(ui::BAR));
                let mut client: RECT = zeroed();
                GetClientRect(hwnd, &mut client);
                let (w, h) = (client.right, client.bottom);
                let child = |class: &str, text: &[u16], id: usize, style: u32, r: RECT| {
                    let hwnd_child = CreateWindowExW(
                        0, wide(class).as_ptr(), text.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                        r.left, r.top, r.right - r.left, r.bottom - r.top, hwnd, id as HMENU, null_mut(), null(),
                    );
                    SendMessageW(hwnd_child, WM_SETFONT, font as usize, 0);
                    hwnd_child
                };
                let mut heading: Vec<u16> = ask.heading.encode_utf16().collect();
                heading.push(0);
                let head = child("STATIC", &heading, HEADING, 0, RECT { left: px(18), top: px(16), right: w - px(18), bottom: px(40) });
                SendMessageW(head, WM_SETFONT, title as usize, 0);
                child(
                    "EDIT", &ask.body, TEXT,
                    if ask.scrolls { WS_VSCROLL } else { 0 } | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
                    RECT { left: px(18), top: px(46), right: w - px(18), bottom: h - px(56) },
                );
                let button = |text: &str, id: usize, right: i32| {
                    let mut text: Vec<u16> = text.encode_utf16().collect();
                    text.push(0);
                    let made = child(
                        "BUTTON", &text, id, BS_OWNERDRAW as u32,
                        RECT { left: right - px(96), top: h - px(44), right, bottom: h - px(14) },
                    );
                    ui::track_hover(made);
                    made
                };
                if ask.yes_no {
                    let yes = button("Yes", YES, w - px(18) - px(104)); // first, so Tab goes on to No
                    button("No", NO, w - px(18));
                    SetFocus(yes);
                } else {
                    let ok = button("OK", OK, w - px(18));
                    SetFocus(ok);
                }
                0
            }
            WM_DRAWITEM => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                ui::draw_dialog_button(item, item.CtlID as usize != NO, app(|a| a.scale));
                1
            }
            WM_COMMAND => {
                let id = wp & 0xFFFF;
                let yes_no = state().yes_no;
                state().answer = match id {
                    YES => IDYES,
                    NO => IDNO,
                    // Enter: the button the keyboard is on.
                    1 if yes_no => if GetFocus() == GetDlgItem(hwnd, NO as i32) { IDNO } else { IDYES },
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
                SetTextColor(wp as HDC, ui::bgr(ui::TEXT));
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

/// The icons are numbers in one field, not separate bits.
fn heading(flags: u32) -> &'static str {
    match flags & 0xF0 {
        MB_ICONERROR => "Error",
        MB_ICONWARNING => "Warning",
        MB_ICONQUESTION => "Question",
        _ => "ScreenRust",
    }
}

/// An edit box only starts a new line at "\r\n".
fn edit_text(text: &str) -> String {
    text.lines().collect::<Vec<_>>().join("\r\n")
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
        let body = (lines * 20).clamp(20, 280);
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        // The title bar comes on top of the height the text and the buttons need.
        let mut frame = RECT { left: 0, top: 0, right: px(560), bottom: px(110 + body) };
        AdjustWindowRectEx(&mut frame, style, 0, WS_EX_DLGMODALFRAME);
        let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
        let r = centered(at, w.min(at.right - at.left - px(40)), h.min(at.bottom - at.top - px(40)));
        let heading = heading(flags);
        let body_text = wide(&edit_text(text));
        let mut ask = Box::new(Ask {
            heading,
            body: body_text,
            yes_no: flags & 0xF == MB_YESNO,
            scrolls: lines * 20 > 280,
            answer: 0,
            brush: null_mut(),
        });
        let title = wide("ScreenRust");
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME, class.as_ptr(), title.as_ptr(), style,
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
    fn each_kind_has_its_own_heading() {
        let all = [MB_ICONERROR, MB_YESNO | MB_ICONWARNING, MB_YESNO | MB_ICONQUESTION, MB_ICONINFORMATION, 0].map(heading);
        assert_eq!(all, ["Error", "Warning", "Question", "ScreenRust", "ScreenRust"]);
    }

    #[test]
    fn lines_break_in_the_edit_box() {
        assert_eq!(edit_text("a\nb\r\nc"), "a\r\nb\r\nc");
    }

    #[test]
    fn the_window_is_centered_on_its_owner() {
        let owner = RECT { left: 100, top: 50, right: 900, bottom: 650 };
        let r = centered(owner, 480, 130);
        assert_eq!((r.left, r.top), (260, 285));
        assert_eq!((r.right - r.left, r.bottom - r.top), (480, 130));
    }
}
