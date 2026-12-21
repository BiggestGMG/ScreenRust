//! The editing area: painting, mouse and wheel.
use crate::doc::{self, Guide, Item, Snap, pt};
use crate::{App, app, gfx::Bitmap, hotkey, ui};
use std::{mem::zeroed, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, Graphics::GdiPlus::*, UI::Input::KeyboardAndMouse::*,
    UI::WindowsAndMessaging::*,
};

/// The part of the window the image or clip list lives in.
pub fn area(client: RECT, a: &App) -> RECT {
    // The Video page has a rail on each side; the Gallery and the editor have at most one.
    let (left, right) = if a.library() { (a.layout.rail, a.layout.rail_right) } else { (a.layout.rail, 0) };
    RECT { left, top: a.layout.top, right: client.right - right, bottom: client.bottom - a.layout.bottom }
}

#[derive(Clone, Copy)]
pub enum Drag {
    None,
    Ink(Option<Snap>),
    Erase { saved: bool },
    ShapeNew,
    ShapeMove { last: POINT, saved: bool },
    ShapeHandle { second: bool, saved: bool },
    Guide { last: POINT },
    Crop { start: POINT },
    Pan { last: POINT },
}

/// Screen placement of the visible image and the scale used, or None without a snip.
pub fn placement(a: &mut App, client: RECT) -> Option<(RECT, f64)> {
    let v = a.view.as_ref()?;
    Some(doc::view_rect(area(client, a), v.w, v.ht, a.zoom, &mut a.pan))
}

fn client() -> RECT {
    let main = app(|a| a.main);
    let mut r: RECT = unsafe { zeroed() };
    unsafe { GetClientRect(main, &mut r) };
    r
}

/// Screen point to image point, the scale, and whether it is over the image.
fn to_image(p: POINT) -> Option<(POINT, f64, bool)> {
    let client = client();
    app(|a| {
        let (r, k) = placement(a, client)?;
        let area = area(client, a);
        let crop = a.doc.as_ref()?.crop;
        let at = pt(
            crop.left + ((p.x - r.left) as f64 / k).floor() as i32,
            crop.top + ((p.y - r.top) as f64 / k).floor() as i32,
        );
        let visible = p.x >= area.left && p.y >= area.top && p.y < area.bottom;
        let inside = visible && p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
        Some((at, k, inside))
    })
}

/// Start a gesture. Returns true when the pixels changed.
fn press(a: &mut App, p: POINT, k: f64) -> bool {
    let tolerance = 14.0 / k;
    if let Some(g) = a.guide {
        // Ink starts on a guide's edge; its body is for moving it.
        if matches!(a.tool, crate::PEN | crate::PENCIL | crate::HIGHLIGHT)
            && let Some(snap) = g.snap_at(p, tolerance)
        {
            let start = g.apply(snap, p);
            return a.begin_stroke(start, Some(snap));
        }
        if g.contains(p) {
            a.drag = Drag::Guide { last: p };
            return false;
        }
    }
    match a.tool {
        crate::PEN | crate::PENCIL | crate::HIGHLIGHT => a.begin_stroke(p, None),
        crate::ERASER => {
            a.drag = Drag::Erase { saved: false };
            a.erase(p)
        }
        crate::SHAPES => {
            let near = |q: POINT| (p.x - q.x).abs() as f64 <= tolerance && (p.y - q.y).abs() as f64 <= tolerance;
            let Some(d) = &mut a.doc else { return false };
            // Handles of the selected shape come first, then any shape, else a new one.
            if let Some(Item::Shape { a: from, b: to, .. }) = a.selected.and_then(|i| d.items.get(i))
                && (near(*from) || near(*to))
            {
                a.drag = Drag::ShapeHandle { second: near(*to), saved: false };
                return true;
            }
            if let Some(i) = d.items.iter().rposition(|s| matches!(s, Item::Shape { .. }) && s.hit(p)) {
                a.selected = Some(i);
                a.drag = Drag::ShapeMove { last: p, saved: false };
                return true;
            }
            d.checkpoint();
            d.items.push(Item::Shape {
                kind: a.shape, argb: doc::COLORS[a.colors[3]].1, fill: a.fill.map(|c| doc::COLORS[c].1),
                width: doc::SIZES[a.sizes[3]] as f32, a: p, b: p,
            });
            a.selected = Some(d.items.len() - 1);
            a.drag = Drag::ShapeNew;
            true
        }
        crate::CROP => {
            a.drag = Drag::Crop { start: p };
            a.cropping = None;
            true
        }
        _ => false,
    }
}

/// Continue a gesture. Returns true when the pixels changed.
fn drag_to(a: &mut App, p: POINT) -> bool {
    match a.drag {
        Drag::None | Drag::Pan { .. } => false,
        Drag::Ink(snap) => {
            let p = match (snap, a.guide) {
                (Some(s), Some(g)) => g.apply(s, p),
                _ => p,
            };
            if let Some(Item::Stroke { pts, .. }) = a.doc.as_mut().and_then(|d| d.items.last_mut()) {
                pts.push(p);
                return true;
            }
            false
        }
        Drag::Erase { .. } => a.erase(p),
        Drag::ShapeNew | Drag::ShapeHandle { .. } | Drag::ShapeMove { .. } => {
            let (Some(d), Some(i)) = (a.doc.as_mut(), a.selected) else { return false };
            let saved = match a.drag {
                Drag::ShapeMove { saved, .. } | Drag::ShapeHandle { saved, .. } => saved,
                _ => true,
            };
            if !saved {
                d.checkpoint();
            }
            match (a.drag, d.items.get_mut(i)) {
                (Drag::ShapeNew, Some(Item::Shape { b, .. })) => *b = p,
                (Drag::ShapeHandle { second, .. }, Some(Item::Shape { a: from, b: to, .. })) => {
                    *(if second { to } else { from }) = p;
                    a.drag = Drag::ShapeHandle { second, saved: true };
                }
                (Drag::ShapeMove { last, .. }, Some(item)) => {
                    item.translate(p.x - last.x, p.y - last.y);
                    a.drag = Drag::ShapeMove { last: p, saved: true };
                }
                _ => return false,
            }
            true
        }
        Drag::Guide { last } => {
            if let Some(g) = &mut a.guide {
                g.move_by(p.x - last.x, p.y - last.y);
                a.drag = Drag::Guide { last: p };
            }
            false
        }
        Drag::Crop { start } => {
            let d = a.doc.as_ref();
            a.cropping = d.and_then(|d| {
                let c = d.crop;
                let r = RECT {
                    left: start.x.min(p.x).max(c.left), top: start.y.min(p.y).max(c.top),
                    right: start.x.max(p.x).min(c.right), bottom: start.y.max(p.y).min(c.bottom),
                };
                (r.right - r.left > 4 && r.bottom - r.top > 4).then_some(r)
            });
            false
        }
    }
}

/// Mouse messages for the main window. Returns false when not handled.
pub fn mouse(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    let at = crate::point(lp);
    if app(|a| a.library()) {
        let client = client();
        let area = app(|a| area(client, a));
        // Wheel messages carry screen coordinates, but only the direction matters there.
        return crate::video::mouse(area, msg, wp, at);
    }
    match msg {
        WM_LBUTTONDOWN => {
            unsafe { SetFocus(hwnd) }; // so Delete, Enter and Esc reach the canvas
            if let Some((p, k, true)) = to_image(at) {
                let changed = app(|a| press(a, p, k));
                unsafe { SetCapture(hwnd) };
                if changed {
                    crate::changed();
                } else {
                    crate::repaint();
                }
            }
        }
        WM_MBUTTONDOWN => {
            app(|a| a.drag = Drag::Pan { last: at });
            unsafe { SetCapture(hwnd) };
        }
        WM_MOUSEMOVE => {
            // MK_LBUTTON or MK_MBUTTON: ignore moves once the buttons are up.
            if wp & 0x11 == 0 {
                return true;
            }
            let pan = app(|a| {
                let Drag::Pan { last } = a.drag else { return false };
                a.pan = (a.pan.0 + at.x - last.x, a.pan.1 + at.y - last.y);
                a.drag = Drag::Pan { last: at };
                true
            });
            if pan {
                crate::repaint();
            } else if app(|a| !matches!(a.drag, Drag::None))
                && let Some((p, _, _)) = to_image(at)
            {
                if app(|a| drag_to(a, p)) {
                    crate::changed();
                } else {
                    crate::repaint();
                }
            }
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let ended = app(|a| {
                let was = std::mem::replace(&mut a.drag, Drag::None);
                // A click without a drag leaves no shape behind.
                if matches!(was, Drag::ShapeNew)
                    && let Some(d) = &mut a.doc
                    && matches!(d.items.last(), Some(Item::Shape { a, b, .. }) if (a.x - b.x).abs() + (a.y - b.y).abs() < 4)
                {
                    d.cancel();
                    a.selected = None;
                    a.view = Some(d.render());
                    return false;
                }
                // Only gestures that changed something are copied and saved.
                matches!(
                    was,
                    Drag::Ink(_) | Drag::ShapeNew | Drag::Erase { saved: true }
                        | Drag::ShapeMove { saved: true, .. } | Drag::ShapeHandle { saved: true, .. }
                )
            });
            unsafe { ReleaseCapture() };
            if ended {
                crate::changed();
                crate::sync();
            }
        }
        WM_MOUSEWHEEL => wheel(hwnd, wp, at),
        _ => return false,
    }
    true
}

fn wheel(hwnd: HWND, wp: WPARAM, screen: POINT) {
    let steps = ((wp >> 16) as u16 as i16 / 120) as i32;
    let keys = wp & 0xFFFF; // MK_SHIFT = 4, MK_CONTROL = 8
    if keys & 8 != 0 {
        return crate::zoom_by(steps);
    }
    // Wheel messages carry screen coordinates.
    let mut p = screen;
    unsafe { ScreenToClient(hwnd, &mut p) };
    let over_guide = to_image(p).is_some_and(|(q, _, _)| app(|a| a.guide.is_some_and(|g| g.contains(q))));
    app(|a| {
        if over_guide {
            if let Some(g) = &mut a.guide {
                g.wheel(steps);
            }
        } else if keys & 4 != 0 {
            a.pan.0 += steps * 80;
        } else {
            a.pan.1 += steps * 80;
        }
    });
    crate::repaint();
}

/// A faint drafting-table grid behind the snip.
fn dot_grid(mem: HDC, area: RECT, step: i32) {
    let tile = Bitmap::new(step, step);
    tile.draw(|dc| {
        ui::fill(dc, &RECT { left: 0, top: 0, right: step, bottom: step }, ui::CANVAS);
        ui::fill(dc, &RECT { left: 0, top: 0, right: 2, bottom: 2 }, ui::DOT);
    });
    unsafe {
        let brush = CreatePatternBrush(tile.h);
        FillRect(mem, &area, brush);
        DeleteObject(brush);
    }
}

fn draw_guide(mem: HDC, guide: Guide, r: RECT, crop: RECT, k: f64) {
    let sx = |x: f64| (r.left as f64 + (x - crop.left as f64) * k) as f32;
    let sy = |y: f64| (r.top as f64 + (y - crop.top as f64) * k) as f32;
    let mut labels: Vec<(f32, f32, String)> = Vec::new();
    unsafe {
        let mut g = null_mut();
        GdipCreateFromHDC(mem, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let (mut brush, mut pen) = (null_mut(), null_mut());
        GdipCreateSolidFill(0x99DDE3EC, &mut brush);
        GdipCreatePen1(0xFF303038, 1.0, UnitPixel, &mut pen);
        match guide {
            Guide::Ruler { x, y, degrees } => {
                let (sin, cos) = degrees.to_radians().sin_cos();
                let at = |u: f64, v: f64| PointF { X: sx(x + u * cos - v * sin), Y: sy(y + u * sin + v * cos) };
                let (l, h) = (doc::RULER_LENGTH / 2.0, doc::RULER_HALF);
                let body = [at(-l, -h), at(l, -h), at(l, h), at(-l, h)];
                GdipFillPolygon(g, brush.cast(), body.as_ptr(), 4, FillModeAlternate);
                for i in 0..=60 {
                    let u = -l + i as f64 * 10.0;
                    let tick = if i % 5 == 0 { 16.0 } else { 8.0 };
                    let (p, q) = (at(u, -h), at(u, -h + tick));
                    GdipDrawLine(g, pen, p.X, p.Y, q.X, q.Y);
                }
                let c = at(0.0, 8.0);
                labels.push((c.X, c.Y, format!("{:.0} deg", degrees)));
            }
            Guide::Protractor { x, y, radius } => {
                let d = (radius * 2.0 * k) as f32;
                GdipFillEllipse(g, brush.cast(), sx(x - radius), sy(y - radius), d, d);
                GdipDrawEllipse(g, pen, sx(x - radius), sy(y - radius), d, d);
                for a in (0..360).step_by(5) {
                    let (sin, cos) = (a as f64).to_radians().sin_cos();
                    let inner = radius - if a % 30 == 0 { 16.0 } else { 8.0 };
                    GdipDrawLine(g, pen, sx(x + inner * cos), sy(y - inner * sin), sx(x + radius * cos), sy(y - radius * sin));
                    if a % 30 == 0 {
                        let at = radius - 34.0;
                        labels.push((sx(x + at * cos), sy(y - at * sin), a.to_string()));
                    }
                }
            }
        }
        GdipDeleteBrush(brush.cast());
        GdipDeletePen(pen);
        GdipDeleteGraphics(g);
    }
    for (x, y, s) in labels {
        let (x, y) = (x as i32, y as i32);
        ui::text(mem, &s, RECT { left: x - 40, top: y - 12, right: x + 40, bottom: y + 12 }, 0xFF101014, DT_CENTER);
    }
}

/// Everything under the toolbar buttons, drawn into one bitmap.
#[cfg(test)]
pub fn compose(a: &mut App, client: RECT) -> Bitmap {
    let back = Bitmap::new(client.right.max(1), client.bottom.max(1));
    compose_into(a, client, client, &back);
    back
}

/// Redraw the `clip` part of the window's frame.
fn compose_into(a: &mut App, client: RECT, clip: RECT, back: &Bitmap) {
    let placed = placement(a, client);
    let unit = a.scale * 24 / 96;
    let area = area(client, a);
    let video = a.library();
    back.draw(|mem| unsafe {
        IntersectClipRect(mem, clip.left, clip.top, clip.right, clip.bottom);
        ui::fill(mem, &client, ui::CANVAS);
        dot_grid(mem, area, unit);
        if video {
            crate::video::draw(a, mem, area);
        }
        if let (false, Some((r, k)), Some(v), Some(d)) = (video, placed, &a.view, &a.doc) {
            let edge = RECT { left: r.left - 1, top: r.top - 1, right: r.right + 1, bottom: r.bottom + 1 };
            ui::fill(mem, &edge, ui::LINE);
            SetStretchBltMode(mem, if k > 1.0 { COLORONCOLOR } else { HALFTONE });
            SetBrushOrgEx(mem, 0, 0, null_mut());
            v.draw(|src| {
                StretchBlt(mem, r.left, r.top, r.right - r.left, r.bottom - r.top, src, 0, 0, v.w, v.ht, SRCCOPY);
            });
            let screen = |p: POINT| {
                pt(r.left + ((p.x - d.crop.left) as f64 * k) as i32, r.top + ((p.y - d.crop.top) as f64 * k) as i32)
            };
            if a.tool == crate::SHAPES
                && let Some(Item::Shape { a: from, b: to, .. }) = a.selected.and_then(|i| d.items.get(i))
            {
                for p in [*from, *to] {
                    let q = screen(p);
                    ui::fill(mem, &RECT { left: q.x - 6, top: q.y - 6, right: q.x + 6, bottom: q.y + 6 }, ui::TEXT);
                    ui::fill(mem, &RECT { left: q.x - 4, top: q.y - 4, right: q.x + 4, bottom: q.y + 4 }, ui::ACCENT);
                }
            }
            if let Some(c) = a.cropping {
                let (from, to) = (screen(pt(c.left, c.top)), screen(pt(c.right, c.bottom)));
                let pen = CreatePen(PS_DASH, 1, ui::bgr(ui::ACCENT));
                let old_pen = SelectObject(mem, pen);
                let old_brush = SelectObject(mem, GetStockObject(NULL_BRUSH));
                Rectangle(mem, from.x, from.y, to.x, to.y);
                SelectObject(mem, old_pen);
                SelectObject(mem, old_brush);
                DeleteObject(pen);
            }
            if let Some(g) = a.guide {
                draw_guide(mem, g, r, d.crop, k);
            }
        }
        // Bars go on top so a zoomed image never covers them. Their shade alone
        // separates them from the canvas; no hard dividers.
        ui::fill(mem, &RECT { bottom: area.top, ..client }, ui::BAR);
        ui::fill(mem, &RECT { top: area.bottom, ..client }, ui::BAR);
        ui::fill(mem, &RECT { right: area.left, top: area.top, bottom: area.bottom, left: 0 }, ui::BAR);
        ui::fill(mem, &RECT { left: area.right, top: area.top, bottom: area.bottom, right: client.right }, ui::BAR);

        let mid = (area.top + area.bottom) / 2;
        let line = |y| RECT { top: y, bottom: y + unit, ..area };
        let banner = if hotkey::recording() {
            Some("Press the keys for your shortcut, then release. Esc cancels.")
        } else if a.tool == crate::CROP && a.doc.is_some() && !video {
            Some("Drag the area to keep, then press Enter. Esc cancels.")
        } else {
            None
        };
        if let Some(text) = banner {
            let strip = line(area.bottom - unit - 4);
            ui::fill(mem, &strip, ui::BAR);
            ui::text(mem, text, strip, ui::TEXT, DT_CENTER);
        }
        if a.view.is_none() && !video {
            let start = format!("Press New snip or {}, or open an image.", hotkey::name(a.settings.key));
            ui::text(mem, &start, line(mid - unit), ui::TEXT, DT_CENTER);
            let hint = if a.settings.save {
                "Snips are saved to Pictures\\ScreenRust. Esc cancels a snip."
            } else {
                "Auto-save is off. Esc cancels a snip."
            };
            ui::small(mem, hint, line(mid + 2), ui::MUTED, DT_CENTER);
        }
    });
}

pub fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut client: RECT = zeroed();
        GetClientRect(hwnd, &mut client);
        app(|a| {
            let (w, h) = (client.right.max(1), client.bottom.max(1));
            // A new or resized frame has to be drawn whole.
            let mut clip = ps.rcPaint;
            let back = match a.back.take() {
                Some(b) if (b.w, b.ht) == (w, h) => b,
                _ => {
                    clip = client;
                    Bitmap::new(w, h)
                }
            };
            compose_into(a, client, clip, &back);
            back.blit_to(dc, clip.left, clip.top, clip);
            a.back = Some(back);
        });
        EndPaint(hwnd, &ps);
    }
}
