//! The theme: warm graphite, cream text, one coral accent. Colors, rounded buttons,
//! the tool rail and its icons.
use crate::gfx::wide;
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, Graphics::GdiPlus::*, UI::Controls::*,
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use std::{ptr::null, ptr::null_mut, sync::atomic::AtomicIsize, sync::atomic::Ordering::Relaxed};

// Colors are 0xAARRGGBB.
pub const CANVAS: u32 = 0xFF1F1E1D;
pub const DOT: u32 = 0xFF2B2A27;
pub const BAR: u32 = 0xFF262624;
pub const LINE: u32 = 0xFF5A5750;
pub const TEXT: u32 = 0xFFF5F4EF;
pub const MUTED: u32 = 0xFFA6A099;
pub const ACCENT: u32 = 0xFFD97757;
const ON_ACCENT: u32 = 0xFF201510; // dark ink: white on this orange is hard to read
const ACCENT_HOVER: u32 = 0xFFE2886B;
const ACCENT_DOWN: u32 = 0xFFC5664A;
pub const BUTTON: u32 = 0xFF33322E;
pub const HOVER: u32 = 0xFF3E3D38;
const DOWN: u32 = 0xFF2A2926;
pub const SELECTED: u32 = 0xFF46302A;
const DISABLED: u32 = 0xFF6E685F;

#[derive(Clone, Copy)]
pub enum Icon {
    Pen,
    Pencil,
    Marker,
    Eraser,
    Shapes,
    Color(u32),
    Size(i32),
    Ruler,
    Crop,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Plain,
    Check(bool),
    Chooser,
    Rail(Icon, bool),
    Tab(bool),
}

/// What Windows knows about a button right now.
#[derive(Clone, Copy, Default)]
pub struct State {
    pub disabled: bool,
    pub down: bool,
    pub hover: bool,
    pub focus: bool,
}

pub fn state_of(d: &DRAWITEMSTRUCT) -> State {
    let disabled = d.itemState & ODS_DISABLED != 0;
    State {
        disabled,
        down: d.itemState & ODS_SELECTED != 0,
        hover: !disabled && HOVERED.load(Relaxed) == d.hwndItem as isize,
        // Windows hides focus cues until the keyboard is used.
        focus: d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0,
    }
}

/// GDI wants 0x00BBGGRR.
pub fn bgr(argb: u32) -> u32 {
    (argb & 0xFF00) | (argb >> 16 & 0xFF) | (argb & 0xFF) << 16
}

pub fn fill(dc: HDC, r: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(bgr(color));
        FillRect(dc, r, brush);
        DeleteObject(brush);
    }
}

fn make_font(dpi: i32, size: i32) -> HFONT {
    let face = wide("Segoe UI");
    unsafe { CreateFontW(-size * dpi / 96, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr()) }
}

static SCALE: AtomicIsize = AtomicIsize::new(96);
static FONT_DPI: [AtomicIsize; 2] = [AtomicIsize::new(0), AtomicIsize::new(0)];
static FONTS: [AtomicIsize; 2] = [AtomicIsize::new(0), AtomicIsize::new(0)];

/// The DPI text is drawn at: the Windows scale times the chosen interface size.
pub fn set_scale(dpi: i32) {
    SCALE.store(dpi as isize, Relaxed);
}

/// Body text at 13 logical pixels and captions at 11, rebuilt when the size changes.
pub fn font(dpi: i32, small: bool) -> HFONT {
    let slot = small as usize;
    let mut font = FONTS[slot].load(Relaxed) as HFONT;
    if font.is_null() || FONT_DPI[slot].load(Relaxed) != dpi as isize {
        if !font.is_null() {
            unsafe { DeleteObject(font) };
        }
        font = make_font(dpi, if small { 11 } else { 13 });
        FONTS[slot].store(font as isize, Relaxed);
        FONT_DPI[slot].store(dpi as isize, Relaxed);
    }
    font
}

fn text_with(dc: HDC, font: HFONT, s: &str, mut r: RECT, color: u32, align: u32) {
    unsafe {
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, bgr(color));
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        SelectObject(dc, old);
    }
}

pub fn text(dc: HDC, s: &str, r: RECT, color: u32, align: u32) {
    text_with(dc, font(SCALE.load(Relaxed) as i32, false), s, r, color, align);
}

/// The caption size, for card details and status lines.
pub fn small(dc: HDC, s: &str, r: RECT, color: u32, align: u32) {
    text_with(dc, font(SCALE.load(Relaxed) as i32, true), s, r, color, align);
}

/// Anti-aliased rounded rectangle with an optional 1 px border.
fn rounded_path(g: *mut GpGraphics, r: RECT, radius: f32, fill: u32, border: Option<u32>) {
    let (x, y) = (r.left as f32 + 0.5, r.top as f32 + 0.5);
    let (w, h) = ((r.right - r.left - 1) as f32, (r.bottom - r.top - 1) as f32);
    let d = (radius * 2.0).min(h).min(w);
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        let mut brush = null_mut();
        GdipCreateSolidFill(fill, &mut brush);
        GdipFillPath(g, brush.cast(), path);
        GdipDeleteBrush(brush.cast());
        if let Some(color) = border {
            let mut pen = null_mut();
            GdipCreatePen1(color, 1.0, UnitPixel, &mut pen);
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
    }
}

fn graphics(dc: HDC) -> *mut GpGraphics {
    let mut g = null_mut();
    unsafe {
        GdipCreateFromHDC(dc, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    }
    g
}

pub fn rounded(dc: HDC, r: RECT, radius: f32, fill: u32, border: Option<u32>) {
    let g = graphics(dc);
    rounded_path(g, r, radius, fill, border);
    unsafe { GdipDeleteGraphics(g) };
}

/// A round-capped polyline.
fn stroke(g: *mut GpGraphics, pts: &[(f32, f32)], color: u32, width: f32) {
    let pts: Vec<PointF> = pts.iter().map(|p| PointF { X: p.0, Y: p.1 }).collect();
    unsafe {
        let mut pen = null_mut();
        GdipCreatePen1(color, width, UnitPixel, &mut pen);
        GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
        GdipSetPenLineJoin(pen, LineJoinRound);
        GdipDrawLines(g, pen, pts.as_ptr(), pts.len() as i32);
        GdipDeletePen(pen);
    }
}

/// Icons are drawn on a 24 x 24 grid whose top-left is `(x, y)`.
fn icon(g: *mut GpGraphics, icon: Icon, x: f32, y: f32, k: f32, ink: u32, disabled: bool) {
    let line = |pts: &[(f32, f32)], color: u32, width: f32| {
        let at: Vec<(f32, f32)> = pts.iter().map(|p| (x + p.0 * k, y + p.1 * k)).collect();
        stroke(g, &at, color, width * k);
    };
    let dot = |cx: f32, cy: f32, radius: f32, color: u32| unsafe {
        let mut brush = null_mut();
        GdipCreateSolidFill(color, &mut brush);
        let d = radius * 2.0 * k;
        GdipFillEllipse(g, brush.cast(), x + (cx - radius) * k, y + (cy - radius) * k, d, d);
        GdipDeleteBrush(brush.cast());
    };
    match icon {
        Icon::Pen => {
            line(&[(4.0, 20.0), (6.0, 14.0), (16.0, 4.0), (20.0, 8.0), (10.0, 18.0), (4.0, 20.0)], ink, 1.6);
            line(&[(13.0, 7.0), (17.0, 11.0)], ink, 1.6);
        }
        Icon::Pencil => {
            line(&[(4.0, 20.0), (5.0, 15.0), (15.0, 5.0), (19.0, 9.0), (9.0, 19.0), (4.0, 20.0)], ink, 1.6);
            line(&[(5.0, 15.0), (9.0, 19.0)], ink, 1.6);
            line(&[(8.0, 16.0), (17.0, 7.0)], ink, 1.2);
        }
        Icon::Marker => {
            line(&[(7.0, 14.0), (15.0, 4.0), (20.0, 8.0), (12.0, 18.0), (7.0, 14.0)], ink, 1.6);
            line(&[(7.0, 14.0), (5.0, 18.0), (8.0, 20.0), (12.0, 18.0)], ink, 1.6);
            line(&[(4.0, 22.0), (20.0, 22.0)], if disabled { ink } else { ACCENT }, 2.5);
        }
        Icon::Eraser => {
            line(&[(3.0, 15.0), (13.0, 5.0), (21.0, 13.0), (14.0, 20.0), (8.0, 20.0), (3.0, 15.0)], ink, 1.6);
            line(&[(8.0, 10.0), (16.0, 18.0)], ink, 1.6);
            line(&[(8.0, 20.0), (21.0, 20.0)], ink, 1.6);
        }
        Icon::Shapes => {
            line(&[(3.0, 4.0), (13.0, 4.0), (13.0, 14.0), (3.0, 14.0), (3.0, 4.0)], ink, 1.6);
            let mut circle = Vec::new();
            for step in 0..=24 {
                let a = step as f32 * std::f32::consts::TAU / 24.0;
                circle.push((15.0 + 6.0 * a.cos(), 15.0 + 6.0 * a.sin()));
            }
            line(&circle, ink, 1.6);
        }
        Icon::Color(color) => {
            dot(12.0, 12.0, 10.0, ink);
            dot(12.0, 12.0, 8.5, if disabled { DISABLED } else { color });
        }
        Icon::Size(size) => dot(12.0, 12.0, (size as f32 / 2.0).clamp(1.5, 10.0), ink),
        Icon::Ruler => {
            line(&[(2.0, 8.0), (22.0, 8.0), (22.0, 17.0), (2.0, 17.0), (2.0, 8.0)], ink, 1.6);
            for i in 0..4 {
                let at = 6.0 + i as f32 * 4.0;
                line(&[(at, 8.0), (at, if i % 2 == 0 { 12.0 } else { 14.0 })], ink, 1.3);
            }
        }
        Icon::Crop => {
            line(&[(7.0, 2.0), (7.0, 17.0), (22.0, 17.0)], ink, 1.8);
            line(&[(2.0, 7.0), (17.0, 7.0), (17.0, 22.0)], ink, 1.8);
        }
    }
}

/// Draw one button into `r`, over whatever color its bar has.
pub fn button(dc: HDC, r: RECT, kind: Kind, label: &str, state: State, dpi: i32) {
    let k = dpi as f32 / 96.0;
    let px = |v: i32| v * dpi / 96;
    let State { disabled, down, hover, focus } = state;
    let pick = |normal, hovered, pressed| if down { pressed } else if hover { hovered } else { normal };

    let (back, border) = match kind {
        Kind::Primary => (pick(ACCENT, ACCENT_HOVER, ACCENT_DOWN), None),
        Kind::Tab(true) => (SELECTED, Some(ACCENT)),
        Kind::Tab(false) => (pick(BAR, HOVER, DOWN), None),
        Kind::Rail(_, true) if !disabled => (SELECTED, Some(ACCENT)),
        Kind::Rail(..) | Kind::Check(_) => (pick(BAR, HOVER, DOWN), None),
        _ if disabled => (BAR, Some(LINE)),
        _ => (pick(BUTTON, HOVER, DOWN), None),
    };
    let ink = match kind {
        _ if disabled => DISABLED,
        Kind::Primary => ON_ACCENT,
        Kind::Tab(false) => MUTED,
        _ => TEXT,
    };
    let border = if focus { Some(TEXT) } else { border };
    let mid = ((r.top + r.bottom) / 2) as f32;
    fill(dc, &r, BAR);
    let g = graphics(dc);
    // Pills for chips and tabs, a soft rectangle for everything else.
    let radius = match kind {
        Kind::Rail(..) => 8.0 * k,
        Kind::Tab(_) | Kind::Check(_) => (r.bottom - r.top) as f32 / 2.0,
        _ => 7.0 * k,
    };
    rounded_path(g, r, radius, back, border);

    let mut area = r;
    let mut align = DT_CENTER;
    match kind {
        Kind::Check(on) => {
            // A small switch: the knob side and the fill both say on or off.
            let (w, h) = (px(30), px(16));
            let top = (r.top + r.bottom - h) / 2;
            let track = RECT { left: r.left + px(6), top, right: r.left + px(6) + w, bottom: top + h };
            rounded_path(g, track, h as f32 / 2.0, if on { ACCENT } else { CANVAS }, Some(if on { ACCENT } else { MUTED }));
            let x = if on { track.right - h } else { track.left };
            let knob = RECT { left: x + px(3), top: top + px(3), right: x + h - px(3), bottom: top + h - px(3) };
            rounded_path(g, knob, h as f32, if on { ON_ACCENT } else { MUTED }, None);
            area.left = track.right + px(8);
            align = DT_LEFT;
        }
        Kind::Chooser => {
            area.left += px(14);
            let x = r.right as f32 - 15.0 * k;
            let chevron = [(x - 3.5 * k, mid - 2.0 * k), (x, mid + 1.5 * k), (x + 3.5 * k, mid - 2.0 * k)];
            stroke(g, &chevron, if disabled { DISABLED } else { MUTED }, 1.6 * k);
            align = DT_LEFT;
        }
        Kind::Rail(which, _) => {
            // Short buttons keep only the icon, scaled to what fits.
            let captioned = r.bottom - r.top >= px(44);
            let size = if captioned { 0.92 * k } else { ((r.bottom - r.top) as f32 / 28.0).min(k * 0.92) };
            let x = ((r.left + r.right) / 2) as f32 - 12.0 * size;
            let y = if captioned { r.top as f32 + 5.0 * k } else { mid - 12.0 * size };
            icon(g, which, x, y, size, ink, disabled);
            area.top = if captioned { r.bottom - px(19) } else { r.bottom };
        }
        _ => {}
    }
    unsafe { GdipDeleteGraphics(g) };
    if area.bottom <= area.top {
        return;
    }
    let small = matches!(kind, Kind::Rail(..));
    text_with(dc, font(dpi, small), label, area, if small && !disabled { MUTED } else { ink }, align);
}

static HOVERED: AtomicIsize = AtomicIsize::new(0);
static BUTTON_PROC: AtomicIsize = AtomicIsize::new(0);

/// Owner-drawn buttons get no hover notice, so watch their mouse messages.
pub fn track_hover(button: HWND) {
    let new: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = hover_proc;
    let old = unsafe { SetWindowLongPtrW(button, GWLP_WNDPROC, new as usize as isize) };
    BUTTON_PROC.store(old, Relaxed);
}

unsafe extern "system" fn hover_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    const LEAVE: u32 = 0x02A3; // WM_MOUSELEAVE
    unsafe {
        // The default erase paints the button gray before our drawing: that was the flicker.
        if msg == WM_ERASEBKGND {
            return 1;
        }
        if msg == WM_MOUSEMOVE && HOVERED.swap(hwnd as isize, Relaxed) != hwnd as isize {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut track);
            InvalidateRect(hwnd, null(), 0);
        } else if msg == LEAVE {
            let _ = HOVERED.compare_exchange(hwnd as isize, 0, Relaxed, Relaxed);
            InvalidateRect(hwnd, null(), 0);
        }
        let old: WNDPROC = std::mem::transmute(BUTTON_PROC.load(Relaxed));
        CallWindowProcW(old, hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn colors_swap_to_gdi_order() {
        assert_eq!(super::bgr(0xFF11_2233), 0x0033_2211);
    }
}
