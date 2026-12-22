//! The theme: neutral grays, one blue that only marks what is active, red only for recording.
//! Icons come from the font Windows itself uses, so they stay sharp at every size.
use crate::gfx::wide;
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, Graphics::GdiPlus::*, UI::Controls::*,
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use std::{ptr::null, ptr::null_mut, sync::atomic::AtomicIsize, sync::atomic::Ordering::Relaxed};

// Colors are 0xAARRGGBB.
pub const CANVAS: u32 = 0xFF141414;
pub const BAR: u32 = 0xFF1F1F1F;
pub const LINE: u32 = 0xFF454545;
pub const SCROLL: u32 = 0xFF707070;
pub const TEXT: u32 = 0xFFF3F3F3;
pub const MUTED: u32 = 0xFFABABAB;
pub const ACCENT: u32 = 0xFF4CA0FF;
pub const ON_ACCENT: u32 = 0xFF071828; // dark ink: white on this blue is hard to read
const ACCENT_HOVER: u32 = 0xFF70B4FF;
const ACCENT_DOWN: u32 = 0xFF3A8AE6;
const BUTTON: u32 = 0xFF2D2D2D;
pub const HOVER: u32 = 0xFF3A3A3A;
const DOWN: u32 = 0xFF262626;
pub const SELECTED: u32 = 0xFF20374F;
const DISABLED: u32 = 0xFF707070;
const RECORD: u32 = 0xFFF0565B;
const RECORDING: u32 = 0xFFC4353A;
pub const STAR: u32 = 0xFFF2B93B;

/// Letters of "Segoe MDL2 Assets", which every Windows 10 and 11 has.
pub mod glyph {
    pub const PLAY: char = '\u{E768}';
    pub const EDIT: char = '\u{E70F}';
    pub const STAR: char = '\u{E734}';
    pub const STAR_FULL: char = '\u{E735}';
    pub const RENAME: char = '\u{E8AC}';
    pub const COPY: char = '\u{E8C8}';
    pub const UPLOAD: char = '\u{E898}';
    pub const MUTE: char = '\u{E74F}';
    pub const COMPRESS: char = '\u{E73F}';
    pub const MERGE: char = '\u{E71B}';
    pub const DELETE: char = '\u{E74D}';
    pub const FOLDER: char = '\u{E838}';
    pub const VIDEO: char = '\u{E714}';
    pub const PICTURE: char = '\u{E8B9}';
    pub const PEN: char = '\u{E76D}';
    pub const PENCIL: char = '\u{E70F}';
    pub const MARKER: char = '\u{E7E6}';
    pub const ERASER: char = '\u{E75C}';
    pub const RULER: char = '\u{ED5E}';
    pub const CROP: char = '\u{E7A8}';
}

#[derive(Clone, Copy)]
pub enum Icon {
    Glyph(char),
    Shapes,
    Color(u32),
    Size(i32),
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Plain,
    Check(bool),
    Chooser,
    Rail(Icon, bool),
    Tab(bool),
    /// A row in the list of things to do with a clip.
    Action(char),
    Record(bool),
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

#[derive(Clone, Copy)]
pub enum Face {
    Body,
    Small,
    Title,
    Glyph,
}

static SCALE: AtomicIsize = AtomicIsize::new(96);
static FONT_DPI: [AtomicIsize; 4] = [const { AtomicIsize::new(0) }; 4];
static FONTS: [AtomicIsize; 4] = [const { AtomicIsize::new(0) }; 4];

/// The DPI text is drawn at: the Windows scale times the chosen interface size.
pub fn set_scale(dpi: i32) {
    SCALE.store(dpi as isize, Relaxed);
}

/// A shared font, rebuilt when the size changes. Callers must not delete it.
pub fn font(dpi: i32, face: Face) -> HFONT {
    let slot = face as usize;
    let mut font = FONTS[slot].load(Relaxed) as HFONT;
    if font.is_null() || FONT_DPI[slot].load(Relaxed) != dpi as isize {
        if !font.is_null() {
            unsafe { DeleteObject(font) };
        }
        let (name, size, weight) = match face {
            Face::Body => ("Segoe UI", 13, 400),
            Face::Small => ("Segoe UI", 12, 400),
            Face::Title => ("Segoe UI Semibold", 17, 600),
            Face::Glyph => ("Segoe MDL2 Assets", 16, 400),
        };
        let name = wide(name);
        font = unsafe {
            CreateFontW(-size * dpi / 96, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, name.as_ptr())
        };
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
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

fn text_as(dc: HDC, face: Face, s: &str, r: RECT, color: u32, align: u32) {
    text_with(dc, font(SCALE.load(Relaxed) as i32, face), s, r, color, align);
}

pub fn text(dc: HDC, s: &str, r: RECT, color: u32, align: u32) {
    text_as(dc, Face::Body, s, r, color, align);
}

/// The caption size, for card details and status lines.
pub fn small(dc: HDC, s: &str, r: RECT, color: u32, align: u32) {
    text_as(dc, Face::Small, s, r, color, align);
}

pub fn title(dc: HDC, s: &str, r: RECT, color: u32, align: u32) {
    text_as(dc, Face::Title, s, r, color, align);
}

pub fn glyph(dc: HDC, c: char, r: RECT, color: u32) {
    text_as(dc, Face::Glyph, c.encode_utf8(&mut [0; 4]), r, color, DT_CENTER);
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

fn dot(g: *mut GpGraphics, x: f32, y: f32, radius: f32, color: u32) {
    unsafe {
        let mut brush = null_mut();
        GdipCreateSolidFill(color, &mut brush);
        GdipFillEllipse(g, brush.cast(), x - radius, y - radius, radius * 2.0, radius * 2.0);
        GdipDeleteBrush(brush.cast());
    }
}

/// The icons no font has, centered on `(x, y)`.
fn icon(g: *mut GpGraphics, icon: Icon, x: f32, y: f32, k: f32, ink: u32, disabled: bool) {
    match icon {
        Icon::Glyph(_) => {}
        Icon::Shapes => {
            let at = |p: &[(f32, f32)]| p.iter().map(|p| (x + p.0 * k, y + p.1 * k)).collect::<Vec<_>>();
            stroke(g, &at(&[(-8.0, -7.0), (2.0, -7.0), (2.0, 3.0), (-8.0, 3.0), (-8.0, -7.0)]), ink, 1.2 * k);
            let circle: Vec<_> = (0..=24)
                .map(|step| (step as f32 * std::f32::consts::TAU / 24.0).sin_cos())
                .map(|(sin, cos)| (3.0 + 5.0 * cos, 3.0 + 5.0 * sin))
                .collect();
            stroke(g, &at(&circle), ink, 1.2 * k);
        }
        Icon::Color(color) => {
            dot(g, x, y, 9.0 * k, ink);
            dot(g, x, y, 7.5 * k, if disabled { DISABLED } else { color });
        }
        Icon::Size(size) => dot(g, x, y, (size as f32 / 2.0).clamp(1.5, 9.0) * k, ink),
    }
}

/// Draw one button into `r`, over whatever color its bar has.
pub fn button(dc: HDC, r: RECT, kind: Kind, label: &str, state: State, dpi: i32) {
    let k = dpi as f32 / 96.0;
    let px = |v: i32| v * dpi / 96;
    let State { disabled, down, hover, focus } = state;
    let pick = |normal, hovered, pressed| if down { pressed } else if hover { hovered } else { normal };

    let back = match kind {
        Kind::Rail(_, true) if !disabled => SELECTED,
        // Quiet until pointed at: these sit in a list and do not need a box each.
        Kind::Tab(_) | Kind::Rail(..) | Kind::Check(_) | Kind::Action(_) => pick(BAR, HOVER, DOWN),
        _ if disabled => DOWN,
        Kind::Primary => pick(ACCENT, ACCENT_HOVER, ACCENT_DOWN),
        Kind::Record(true) => pick(RECORDING, RECORD, RECORDING),
        _ => pick(BUTTON, HOVER, DOWN),
    };
    let ink = match kind {
        _ if disabled => DISABLED,
        Kind::Primary => ON_ACCENT,
        Kind::Tab(false) => MUTED,
        _ => TEXT,
    };
    let mid = ((r.top + r.bottom) / 2) as f32;
    fill(dc, &r, BAR);
    let g = graphics(dc);
    rounded_path(g, r, 4.0 * k, back, focus.then_some(TEXT));

    let mut area = r;
    let mut align = DT_CENTER;
    let mut symbol = None; // text, so drawn after the shapes
    match kind {
        Kind::Check(on) => {
            // A small switch: the knob side and the fill both say on or off.
            let (w, h) = (px(30), px(16));
            let top = (r.top + r.bottom - h) / 2;
            let track = RECT { left: r.left + px(6), top, right: r.left + px(6) + w, bottom: top + h };
            let (track_fill, edge) = if disabled { (BAR, DISABLED) } else if on { (ACCENT, ACCENT) } else { (BAR, MUTED) };
            rounded_path(g, track, h as f32 / 2.0, track_fill, Some(edge));
            let x = if on { track.right - h } else { track.left };
            let knob = RECT { left: x + px(3), top: top + px(3), right: x + h - px(3), bottom: top + h - px(3) };
            rounded_path(g, knob, h as f32, if disabled { DISABLED } else if on { ON_ACCENT } else { MUTED }, None);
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
        Kind::Tab(true) => {
            let line = RECT { left: r.left + px(10), right: r.right - px(10), top: r.bottom - px(3).max(2), bottom: r.bottom };
            rounded_path(g, line, 1.0, ACCENT, None);
        }
        Kind::Action(which) => {
            symbol = Some((which, RECT { left: r.left + px(6), right: r.left + px(34), ..r }));
            area.left += px(40);
            align = DT_LEFT;
        }
        Kind::Record(on) => {
            let x = r.left as f32 + 17.0 * k;
            if on {
                let half = 4.0 * k;
                let stop = RECT { left: (x - half) as i32, right: (x + half) as i32, top: (mid - half) as i32, bottom: (mid + half) as i32 };
                rounded_path(g, stop, 1.0, TEXT, None);
            } else {
                dot(g, x, mid, 5.0 * k, if disabled { DISABLED } else { RECORD });
            }
            area.left += px(28);
            align = DT_LEFT;
        }
        Kind::Rail(which, _) => {
            // Short buttons keep only the icon.
            let captioned = r.bottom - r.top >= px(44);
            let y = if captioned { r.top + px(17) } else { (r.top + r.bottom) / 2 };
            let fit = k.min((r.bottom - r.top) as f32 / 20.0);
            icon(g, which, ((r.left + r.right) / 2) as f32, y as f32, fit, ink, disabled);
            if let Icon::Glyph(c) = which {
                symbol = Some((c, RECT { top: y - px(12), bottom: y + px(12), ..r }));
            }
            area.top = if captioned { r.bottom - px(20) } else { r.bottom };
        }
        _ => {}
    }
    unsafe { GdipDeleteGraphics(g) };
    if let Some((c, at)) = symbol {
        text_with(dc, font(dpi, Face::Glyph), c.encode_utf8(&mut [0; 4]), at, ink, DT_CENTER);
    }
    if area.bottom <= area.top {
        return;
    }
    let small = matches!(kind, Kind::Rail(..));
    text_with(dc, font(dpi, if small { Face::Small } else { Face::Body }), label, area, if small && !disabled { MUTED } else { ink }, align);
}

/// Paint an owner-drawn button in one go: the classic controls ignore dark colors.
pub fn draw_item(d: &DRAWITEMSTRUCT, kind: Kind, label: &str, dpi: i32) {
    let r = d.rcItem;
    let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
    let back = crate::gfx::Bitmap::new(w, h);
    back.draw(|dc| {
        button(dc, RECT { left: 0, top: 0, right: w, bottom: h }, kind, label, state_of(d), dpi);
        unsafe { BitBlt(d.hDC, r.left, r.top, w, h, dc, 0, 0, SRCCOPY) };
    });
}

/// The same for a small window's button, whose words are its own title.
pub fn draw_dialog_button(d: &DRAWITEMSTRUCT, primary: bool, dpi: i32) {
    let mut text = [0u16; 32];
    let len = unsafe { GetWindowTextW(d.hwndItem, text.as_mut_ptr(), text.len() as i32) }.max(0) as usize;
    draw_item(d, if primary { Kind::Primary } else { Kind::Plain }, &String::from_utf16_lossy(&text[..len]), dpi);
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

    /// Every pair of colors that carries words, by the WCAG formula: 4.5 is the least for text.
    #[test]
    fn words_stay_readable() {
        use super::*;
        let light = |c: u32| {
            let part = |shift: u32| {
                let v = (c >> shift & 0xFF) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        for (ink, back) in [
            (TEXT, BAR), (TEXT, CANVAS), (TEXT, BUTTON), (TEXT, HOVER), (TEXT, SELECTED), (TEXT, RECORDING),
            (MUTED, BAR), (MUTED, CANVAS), (MUTED, HOVER), (MUTED, SELECTED), (ON_ACCENT, ACCENT), (ON_ACCENT, ACCENT_DOWN),
        ] {
            let (a, b) = (light(ink), light(back));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 4.5, "{ink:08X} on {back:08X} is {ratio:.1}");
        }
    }
}
