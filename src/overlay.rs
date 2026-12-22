//! The frozen screen where the user picks an area, with the snip bar on top.
use crate::{app, gfx, gfx::Bitmap, gfx::wide, settings::*, ui};
use std::{mem::zeroed, ptr::null, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*, Graphics::Dwm::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};

/// Coordinates are overlay-local.
pub struct Snip {
    pub shot: Bitmap,
    pub dim: Bitmap,
    pub windows: Vec<RECT>,
    pub start: Option<POINT>,
    pub cursor: POINT,
    pub lasso: Vec<POINT>,
    pub bar: [RECT; 5],
    pub back: Bitmap, // reused for every frame
}

const BAR_LABELS: [&str; 5] = ["Rectangle", "Free-form", "Window", "Full screen", "Close"];
const CLOSE: usize = 4;

/// Snip bar buttons, centred at the top of a monitor whose top-left is `origin`.
pub fn bar_rects(origin: POINT, width: i32, dpi: i32) -> [RECT; 5] {
    let px = |v: i32| v * dpi / 96;
    let (w, h, gap) = (px(100), px(34), px(4));
    let left = origin.x + (width - (w * 5 + gap * 4)) / 2;
    std::array::from_fn(|i| {
        let x = left + i as i32 * (w + gap);
        RECT { left: x, top: origin.y + px(16), right: x + w, bottom: origin.y + px(16) + h }
    })
}

fn inside(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

pub fn dimmed(shot: &Bitmap) -> Bitmap {
    unsafe {
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = shot.w;
        info.bmiHeader.biHeight = -shot.ht;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let h = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if h.is_null() || bits.is_null() {
            return shot.copy(); // out of memory: not dimmed, but it still works
        }
        let dim = Bitmap { h, w: shot.w, ht: shot.ht };
        dim.draw(|dc| shot.blit_to(dc, 0, 0, RECT { left: 0, top: 0, right: shot.w, bottom: shot.ht }));
        GdiFlush();
        // 61% as bright. AlphaBlend does the same in four times the time.
        for p in std::slice::from_raw_parts_mut(bits.cast::<u32>(), shot.w as usize * shot.ht as usize) {
            *p = ((*p & 0x00FF_00FF) * 156 >> 8 & 0x00FF_00FF) | ((*p & 0x0000_FF00) * 156 >> 8 & 0x0000_FF00);
        }
        dim
    }
}

/// The area that would be captured right now.
fn selection(s: &Snip, mode: usize) -> Option<RECT> {
    let r = if mode == WINDOW_MODE {
        *s.windows.iter().find(|r| inside(r, s.cursor))?
    } else if mode == RECT_MODE {
        gfx::bounds(&[s.start?, s.cursor])?
    } else {
        return None;
    };
    gfx::clamp(r, s.shot.w, s.shot.ht)
}

/// The part of the screen a frame differs from the dimmed shot.
fn changed_area(s: &Snip, mode: usize, dpi: i32) -> RECT {
    let pad = 8 * dpi / 96;
    let mut pts = vec![
        POINT { x: s.bar[0].left, y: s.bar[0].top },
        POINT { x: s.bar[CLOSE].right, y: s.bar[0].bottom },
    ];
    let mut boxes = Vec::new();
    boxes.extend(selection(s, mode));
    if mode == FREE_MODE {
        boxes.extend(gfx::bounds(&s.lasso));
    }
    // The bar only matters while it is shown; a selection replaces it.
    if s.start.is_some() && !boxes.is_empty() {
        pts.clear();
        pts.extend(boxes.iter().map(|r| POINT { x: r.left, y: r.top }));
        pts.extend(boxes.iter().map(|r| POINT { x: r.right, y: r.bottom }));
    } else {
        pts.extend(boxes.iter().map(|r| POINT { x: r.left, y: r.top }));
        pts.extend(boxes.iter().map(|r| POINT { x: r.right, y: r.bottom }));
    }
    let r = gfx::bounds(&pts).unwrap_or(s.bar[0]);
    RECT { left: r.left - pad, top: r.top - pad, right: r.right + pad, bottom: r.bottom + pad }
}

/// Redraw `clip` of the back buffer.
pub fn compose(s: &Snip, mode: usize, dpi: i32, clip: RECT) {
    s.back.draw(|mem| unsafe {
        IntersectClipRect(mem, clip.left, clip.top, clip.right, clip.bottom);
        s.dim.blit_to(mem, clip.left, clip.top, clip);
        let pen = CreatePen(PS_SOLID, 2, ui::bgr(ui::ACCENT));
        let old_pen = SelectObject(mem, pen);
        let old_brush = SelectObject(mem, GetStockObject(NULL_BRUSH));
        if let Some(r) = selection(s, mode) {
            s.shot.blit_to(mem, r.left, r.top, r);
            Rectangle(mem, r.left, r.top, r.right, r.bottom);
        }
        if mode == FREE_MODE && s.start.is_some() && s.lasso.len() > 1 {
            Polyline(mem, s.lasso.as_ptr(), s.lasso.len() as i32);
        }
        SelectObject(mem, old_pen);
        SelectObject(mem, old_brush);
        DeleteObject(pen);
        if s.start.is_none() {
            let pad = 6 * dpi / 96;
            let all = RECT {
                left: s.bar[0].left - pad, top: s.bar[0].top - pad,
                right: s.bar[CLOSE].right + pad, bottom: s.bar[0].bottom + pad,
            };
            ui::rounded(mem, all, (8 * dpi / 96) as f32, ui::BAR, Some(ui::LINE));
            for (i, r) in s.bar.iter().enumerate() {
                let color = if i == mode { ui::ACCENT } else if inside(r, s.cursor) { ui::HOVER } else { ui::BAR };
                ui::rounded(mem, *r, (4 * dpi / 96) as f32, color, None);
                let ink = if i == mode { ui::ON_ACCENT } else { ui::TEXT };
                ui::text(mem, BAR_LABELS[i], *r, ink, DT_CENTER);
            }
        }
    });
}

unsafe extern "system" fn collect_window(hwnd: HWND, list: LPARAM) -> BOOL {
    unsafe {
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || cloaked != 0 {
            return 1;
        }
        // Click-through overlays are invisible to the user's pointer, so skip them.
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 {
            return 1;
        }
        let mut r: RECT = zeroed();
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut r).cast(), size) < 0 {
            GetWindowRect(hwnd, &mut r);
        }
        if r.right > r.left && r.bottom > r.top {
            (*(list as *mut Vec<RECT>)).push(r); // EnumWindows goes front to back
        }
        1
    }
}

/// Freeze the screen, then let the user pick (or return the whole screen).
pub fn start_capture() {
    let (vx, vy, vw, vh, primary) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN),
            GetSystemMetrics(SM_CXSCREEN),
        )
    };
    let shot = gfx::capture(vx, vy, vw, vh);
    let (mode, dpi) = app(|a| (a.settings.mode, a.scale));
    if mode == FULL_MODE {
        return crate::finish(Some(shot));
    }
    let mut windows: Vec<RECT> = Vec::new();
    unsafe { EnumWindows(Some(collect_window), (&raw mut windows) as LPARAM) };
    for r in &mut windows {
        *r = RECT { left: r.left - vx, top: r.top - vy, right: r.right - vx, bottom: r.bottom - vy };
    }
    let dim = dimmed(&shot);
    let back = dim.copy();
    let mut cursor = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut cursor) };
    cursor = POINT { x: cursor.x - vx, y: cursor.y - vy };
    let bar = bar_rects(POINT { x: -vx, y: -vy }, primary, dpi);
    app(|a| a.snip = Some(Snip { shot, dim, windows, start: None, cursor, lasso: Vec::new(), bar, back }));
    unsafe {
        let overlay = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW, wide("ScreenRustOverlay").as_ptr(), null(), WS_POPUP,
            vx, vy, vw, vh, null_mut(), null_mut(), GetModuleHandleW(null()), null(),
        );
        ShowWindow(overlay, SW_SHOW);
        SetForegroundWindow(overlay);
    }
}

fn close(hwnd: HWND, result: Option<Bitmap>) {
    unsafe { DestroyWindow(hwnd) };
    app(|a| a.snip = None);
    crate::finish(result);
}

pub unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let (mode, dpi) = app(|a| (a.settings.mode, a.scale));
        match msg {
            WM_LBUTTONDOWN => {
                let p = crate::point(lp);
                let hit = app(|a| a.snip.as_ref().and_then(|s| s.bar.iter().position(|r| inside(r, p))));
                match hit {
                    Some(CLOSE) => close(hwnd, None),
                    Some(FULL_MODE) => {
                        crate::set_mode(FULL_MODE);
                        let shot = app(|a| a.snip.as_ref().map(|s| s.shot.copy()));
                        close(hwnd, shot);
                    }
                    Some(mode) => {
                        crate::set_mode(mode);
                        InvalidateRect(hwnd, null(), 0);
                    }
                    None => {
                        app(|a| {
                            if let Some(s) = &mut a.snip {
                                s.start = Some(p);
                                s.cursor = p;
                                s.lasso = vec![p];
                            }
                        });
                        SetCapture(hwnd);
                    }
                }
            }
            WM_MOUSEMOVE => {
                let areas = app(|a| {
                    let s = a.snip.as_mut()?;
                    let before = changed_area(s, mode, dpi);
                    s.cursor = crate::point(lp);
                    if mode == FREE_MODE && s.start.is_some() && wp & 1 != 0 {
                        s.lasso.push(crate::point(lp));
                    }
                    Some([before, changed_area(s, mode, dpi)])
                });
                // Windows merges these, so only what moved is redrawn.
                for r in areas.iter().flatten() {
                    InvalidateRect(hwnd, r, 0);
                }
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                let result = app(|a| {
                    let s = a.snip.as_mut()?;
                    s.start?;
                    s.cursor = crate::point(lp);
                    let img = if mode == FREE_MODE {
                        s.shot.crop_polygon(&s.lasso).filter(|i| i.w > 2 && i.ht > 2)
                    } else {
                        selection(s, mode).filter(|r| r.right - r.left > 2 && r.bottom - r.top > 2).map(|r| s.shot.crop(r))
                    };
                    if img.is_none() {
                        s.start = None; // a stray click: keep selecting
                    }
                    img
                });
                match result {
                    Some(img) => close(hwnd, Some(img)),
                    None => {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            WM_RBUTTONUP | WM_CLOSE => close(hwnd, None),
            WM_KEYDOWN if wp == VK_ESCAPE as usize => close(hwnd, None),
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
                return 1;
            }
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                app(|a| {
                    if let Some(s) = &a.snip {
                        let clip = ps.rcPaint;
                        compose(s, mode, dpi, clip);
                        s.back.blit_to(dc, clip.left, clip.top, clip);
                    }
                });
                EndPaint(hwnd, &ps);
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
    fn the_shot_is_dimmed_evenly() {
        let shot = Bitmap::new(3, 2);
        shot.draw(|dc| unsafe {
            PatBlt(dc, 0, 0, 3, 2, WHITENESS);
            SetPixel(dc, 1, 1, 0x00_20_40_80);
        });
        let dim = dimmed(&shot);
        let at = |x, y| dim.draw(|dc| unsafe { GetPixel(dc, x, y) });
        assert_eq!((at(0, 0), at(2, 1), at(1, 1)), (0x9B_9B_9B, 0x9B_9B_9B, 0x13_27_4E));
        assert_eq!(shot.draw(|dc| unsafe { GetPixel(dc, 0, 0) }), 0xFF_FF_FF);
    }
}
