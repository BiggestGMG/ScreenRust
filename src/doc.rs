//! The snip being edited: ink, shapes, crop, undo history, guides and view math.
//! Everything is in pixels of the captured image; no window state in here.
use crate::gfx::Bitmap;
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::*, Graphics::GdiPlus::*};

pub const COLORS: [(&str, u32); 12] = [
    ("Black", 0xFF000000), ("White", 0xFFFFFFFF), ("Gray", 0xFF7A7A7A), ("Red", 0xFFE81123),
    ("Orange", 0xFFF7630C), ("Yellow", 0xFFFFD800), ("Green", 0xFF107C10), ("Lime", 0xFF7FD13B),
    ("Blue", 0xFF0067C0), ("Sky blue", 0xFF4CC2FF), ("Purple", 0xFF881798), ("Pink", 0xFFE3008C),
];
pub const SIZES: [i32; 7] = [1, 2, 4, 6, 10, 16, 24];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ink {
    Pen,
    Pencil,
    Highlighter,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ShapeKind {
    Line,
    Arrow,
    Rect,
    Oval,
}

#[derive(Clone)]
pub enum Item {
    Stroke { ink: Ink, argb: u32, width: f32, pts: Vec<POINT> },
    Shape { kind: ShapeKind, argb: u32, fill: Option<u32>, width: f32, a: POINT, b: POINT },
}

pub fn pt(x: i32, y: i32) -> POINT {
    POINT { x, y }
}

fn segment_distance(p: POINT, a: POINT, b: POINT) -> f64 {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (px, py) = ((p.x - a.x) as f64, (p.y - a.y) as f64);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 { ((px * dx + py * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
    (px - t * dx).hypot(py - t * dy)
}

impl Item {
    /// True when `p` touches the item (eraser and shape selection).
    pub fn hit(&self, p: POINT) -> bool {
        match self {
            Item::Stroke { width, pts, .. } => {
                let reach = *width as f64 / 2.0 + 6.0;
                let next = pts.iter().skip(1).chain(pts.last());
                pts.iter().zip(next).any(|(a, b)| segment_distance(p, *a, *b) <= reach)
            }
            Item::Shape { kind, fill, width, a, b, .. } => {
                let reach = *width as f64 / 2.0 + 6.0;
                let (l, r) = (a.x.min(b.x), a.x.max(b.x));
                let (t, bt) = (a.y.min(b.y), a.y.max(b.y));
                match kind {
                    ShapeKind::Line | ShapeKind::Arrow => segment_distance(p, *a, *b) <= reach,
                    ShapeKind::Rect => {
                        let inside = p.x >= l && p.x <= r && p.y >= t && p.y <= bt;
                        let c = [pt(l, t), pt(r, t), pt(r, bt), pt(l, bt)];
                        (fill.is_some() && inside)
                            || (0..4).any(|i| segment_distance(p, c[i], c[(i + 1) % 4]) <= reach)
                    }
                    ShapeKind::Oval => {
                        let (rx, ry) = (((r - l) as f64 / 2.0).max(1.0), ((bt - t) as f64 / 2.0).max(1.0));
                        let (cx, cy) = ((l + r) as f64 / 2.0, (t + bt) as f64 / 2.0);
                        let d = ((p.x as f64 - cx) / rx).hypot((p.y as f64 - cy) / ry);
                        (fill.is_some() && d <= 1.0) || (d - 1.0).abs() * rx.min(ry) <= reach
                    }
                }
            }
        }
    }

    pub fn translate(&mut self, dx: i32, dy: i32) {
        let shift = |p: &mut POINT| {
            p.x += dx;
            p.y += dy;
        };
        match self {
            Item::Stroke { pts, .. } => pts.iter_mut().for_each(shift),
            Item::Shape { a, b, .. } => {
                shift(a);
                shift(b);
            }
        }
    }
}

type State = (Vec<Item>, RECT);

pub struct Doc {
    pub base: Bitmap,
    pub items: Vec<Item>,
    pub crop: RECT,
    undo: Vec<State>,
    redo: Vec<State>,
}

impl Doc {
    pub fn new(base: Bitmap) -> Doc {
        let crop = RECT { left: 0, top: 0, right: base.w, bottom: base.ht };
        Doc { base, items: Vec::new(), crop, undo: Vec::new(), redo: Vec::new() }
    }

    /// Call before changing `items` or `crop`.
    pub fn checkpoint(&mut self) {
        self.undo.push((self.items.clone(), self.crop));
        // shortcut: whole-list snapshots, capped at 100; switch to diffs if snips get thousands of strokes.
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Drop the change since the last checkpoint without offering it as a redo.
    pub fn cancel(&mut self) {
        if let Some((items, crop)) = self.undo.pop() {
            self.items = items;
            self.crop = crop;
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some((items, crop)) = self.undo.pop() else { return false };
        self.redo.push((std::mem::replace(&mut self.items, items), std::mem::replace(&mut self.crop, crop)));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((items, crop)) = self.redo.pop() else { return false };
        self.undo.push((std::mem::replace(&mut self.items, items), std::mem::replace(&mut self.crop, crop)));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn render(&self) -> Bitmap {
        let full = self.base.copy();
        full.draw(|dc| unsafe {
            let mut g = null_mut();
            GdipCreateFromHDC(dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            for item in &self.items {
                draw_item(g, item);
            }
            GdipDeleteGraphics(g);
        });
        let c = self.crop;
        if (c.left, c.top, c.right, c.bottom) == (0, 0, full.w, full.ht) {
            return full; // this runs on every pen move, so no needless copy
        }
        full.crop(c)
    }
}

unsafe fn draw_item(g: *mut GpGraphics, item: &Item) {
    unsafe {
        let mut pen = null_mut();
        let mut hatch = null_mut();
        match item {
            Item::Stroke { ink: Ink::Pencil, argb, width, .. } => {
                // A dotted hatch gives the grainy pencil look (14 = 70 percent).
                GdipCreateHatchBrush(14, *argb, *argb & 0x00FF_FFFF | 0x2000_0000, &mut hatch);
                GdipCreatePen2(hatch.cast(), *width, UnitPixel, &mut pen);
            }
            Item::Stroke { argb, width, .. } | Item::Shape { argb, width, .. } => {
                GdipCreatePen1(*argb, *width, UnitPixel, &mut pen);
            }
        }
        GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
        GdipSetPenLineJoin(pen, LineJoinRound);
        match item {
            Item::Stroke { pts, .. } => {
                let mut line: Vec<Point> = pts.iter().map(|p| Point { X: p.x, Y: p.y }).collect();
                if line.len() == 1 {
                    line.push(Point { X: line[0].X + 1, Y: line[0].Y });
                }
                // One path per stroke, so a translucent highlighter does not darken itself.
                GdipDrawLinesI(g, pen, line.as_ptr(), line.len() as i32);
            }
            Item::Shape { kind, fill, width, a, b, .. } => {
                let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                let (w, h) = ((a.x - b.x).abs(), (a.y - b.y).abs());
                let mut brush = null_mut();
                if let Some(color) = fill {
                    GdipCreateSolidFill(*color, &mut brush);
                }
                match kind {
                    ShapeKind::Rect => {
                        if !brush.is_null() {
                            GdipFillRectangleI(g, brush.cast(), x, y, w, h);
                        }
                        GdipDrawRectangleI(g, pen, x, y, w, h);
                    }
                    ShapeKind::Oval => {
                        if !brush.is_null() {
                            GdipFillEllipseI(g, brush.cast(), x, y, w, h);
                        }
                        GdipDrawEllipseI(g, pen, x, y, w, h);
                    }
                    ShapeKind::Line | ShapeKind::Arrow => {
                        GdipDrawLineI(g, pen, a.x, a.y, b.x, b.y);
                        if *kind == ShapeKind::Arrow {
                            for tip in arrow_head(*a, *b, *width as f64) {
                                GdipDrawLineI(g, pen, b.x, b.y, tip.x, tip.y);
                            }
                        }
                    }
                }
                if !brush.is_null() {
                    GdipDeleteBrush(brush.cast());
                }
            }
        }
        GdipDeletePen(pen);
        if !hatch.is_null() {
            GdipDeleteBrush(hatch.cast());
        }
    }
}

fn arrow_head(a: POINT, b: POINT, width: f64) -> [POINT; 2] {
    let angle = ((b.y - a.y) as f64).atan2((b.x - a.x) as f64);
    let len = 12.0 + width * 2.0;
    [-0.5f64, 0.5].map(|spread| {
        let t = angle + std::f64::consts::PI + spread;
        pt(b.x + (len * t.cos()).round() as i32, b.y + (len * t.sin()).round() as i32)
    })
}

pub const RULER_LENGTH: f64 = 600.0;
pub const RULER_HALF: f64 = 40.0;

/// Ruler and protractor: ink started on an edge follows it.
#[derive(Clone, Copy, Debug)]
pub enum Guide {
    Ruler { x: f64, y: f64, degrees: f64 },
    Protractor { x: f64, y: f64, radius: f64 },
}

#[derive(Clone, Copy)]
pub enum Snap {
    /// Offset from the ruler's centre line.
    Edge(f64),
    Arc,
}

impl Guide {
    /// Ruler-local coordinates: along the ruler, and across it.
    fn local(x: f64, y: f64, degrees: f64, p: POINT) -> (f64, f64) {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (dx, dy) = (p.x as f64 - x, p.y as f64 - y);
        (dx * cos + dy * sin, -dx * sin + dy * cos)
    }

    pub fn snap_at(&self, p: POINT, tolerance: f64) -> Option<Snap> {
        match *self {
            Guide::Ruler { x, y, degrees } => {
                let (u, v) = Self::local(x, y, degrees, p);
                let edge = if v < 0.0 { -RULER_HALF } else { RULER_HALF };
                (u.abs() <= RULER_LENGTH / 2.0 && (v - edge).abs() <= tolerance).then_some(Snap::Edge(edge))
            }
            Guide::Protractor { x, y, radius } => {
                let d = (p.x as f64 - x).hypot(p.y as f64 - y);
                ((d - radius).abs() <= tolerance).then_some(Snap::Arc)
            }
        }
    }

    pub fn apply(&self, snap: Snap, p: POINT) -> POINT {
        match (*self, snap) {
            (Guide::Ruler { x, y, degrees }, Snap::Edge(edge)) => {
                let (u, _) = Self::local(x, y, degrees, p);
                let (sin, cos) = degrees.to_radians().sin_cos();
                pt((x + u * cos - edge * sin).round() as i32, (y + u * sin + edge * cos).round() as i32)
            }
            (Guide::Protractor { x, y, radius }, Snap::Arc) => {
                let t = (p.y as f64 - y).atan2(p.x as f64 - x);
                pt((x + radius * t.cos()).round() as i32, (y + radius * t.sin()).round() as i32)
            }
            _ => p,
        }
    }

    /// True over the body, where dragging moves the guide.
    pub fn contains(&self, p: POINT) -> bool {
        match *self {
            Guide::Ruler { x, y, degrees } => {
                let (u, v) = Self::local(x, y, degrees, p);
                u.abs() <= RULER_LENGTH / 2.0 && v.abs() < RULER_HALF
            }
            Guide::Protractor { x, y, radius } => (p.x as f64 - x).hypot(p.y as f64 - y) < radius,
        }
    }

    pub fn move_by(&mut self, dx: i32, dy: i32) {
        match self {
            Guide::Ruler { x, y, .. } | Guide::Protractor { x, y, .. } => {
                *x += dx as f64;
                *y += dy as f64;
            }
        }
    }

    /// Mouse wheel: turns the ruler, resizes the protractor.
    pub fn wheel(&mut self, steps: i32) {
        match self {
            Guide::Ruler { degrees, .. } => *degrees = (*degrees + 5.0 * steps as f64).rem_euclid(360.0),
            Guide::Protractor { radius, .. } => *radius = (*radius + 20.0 * steps as f64).clamp(60.0, 1000.0),
        }
    }
}

/// Where a `w` x `h` image goes in `area`, and at what scale. `zoom: None` fits it (never enlarging).
/// `pan` is clamped so the image cannot be dragged out of reach.
pub fn view_rect(area: RECT, w: i32, h: i32, zoom: Option<f64>, pan: &mut (i32, i32)) -> (RECT, f64) {
    let (aw, ah) = ((area.right - area.left - 20).max(1), (area.bottom - area.top - 20).max(1));
    let k = zoom.unwrap_or_else(|| (aw as f64 / w as f64).min(ah as f64 / h as f64).min(1.0));
    let (dw, dh) = (((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1));
    let (mx, my) = (((dw - aw) / 2).max(0), ((dh - ah) / 2).max(0));
    *pan = (pan.0.clamp(-mx, mx), pan.1.clamp(-my, my));
    let x = (area.left + area.right - dw) / 2 + pan.0;
    let y = if dh > ah { (area.top + area.bottom - dh) / 2 + pan.1 } else { area.top + 10 };
    (RECT { left: x, top: y, right: x + dw, bottom: y + dh }, k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::*;

    fn white(w: i32, h: i32) -> Bitmap {
        let b = Bitmap::new(w, h);
        b.draw(|dc| unsafe { PatBlt(dc, 0, 0, w, h, WHITENESS) });
        b
    }

    fn pixel(b: &Bitmap, x: i32, y: i32) -> u32 {
        b.draw(|dc| unsafe { GetPixel(dc, x, y) })
    }

    #[test]
    fn shapes_crop_and_undo() {
        crate::gfx::gdiplus_start();
        let mut doc = Doc::new(white(200, 100));
        doc.checkpoint();
        doc.items.push(Item::Shape {
            kind: ShapeKind::Rect, argb: 0xFF0000FF, fill: Some(0xFFFF0000), width: 4.0,
            a: pt(20, 20), b: pt(80, 60),
        });
        let img = doc.render();
        assert_eq!(pixel(&img, 50, 40), 0x0000FF, "red fill, COLORREF is BGR");
        assert_eq!(pixel(&img, 20, 40), 0xFF0000, "blue outline");
        doc.checkpoint();
        doc.crop = RECT { left: 10, top: 10, right: 110, bottom: 70 };
        assert_eq!((doc.render().w, doc.render().ht), (100, 60));
        assert!(doc.undo());
        assert_eq!(doc.render().w, 200);
        assert!(doc.undo());
        assert!(doc.items.is_empty() && !doc.can_undo());
        assert!(doc.redo() && doc.redo() && !doc.can_redo());
        assert_eq!((doc.items.len(), doc.render().w), (1, 100));
        doc.checkpoint();
        doc.items.clear();
        doc.cancel();
        assert!(doc.items.len() == 1 && !doc.can_redo());
    }

    #[test]
    fn every_tool_leaves_ink_and_can_be_hit() {
        crate::gfx::gdiplus_start();
        for ink in [Ink::Pen, Ink::Pencil, Ink::Highlighter] {
            let mut doc = Doc::new(white(100, 40));
            doc.items.push(Item::Stroke { ink, argb: 0xFF000000, width: 10.0, pts: vec![pt(10, 20), pt(90, 20)] });
            let img = doc.render();
            assert!((10..90).any(|x| pixel(&img, x, 20) != 0xFF_FF_FF), "{ink:?}");
            assert!(doc.items[0].hit(pt(50, 24)) && !doc.items[0].hit(pt(50, 39)));
        }
        for kind in [ShapeKind::Line, ShapeKind::Arrow, ShapeKind::Rect, ShapeKind::Oval] {
            let item = Item::Shape { kind, argb: 0xFF000000, fill: None, width: 4.0, a: pt(0, 50), b: pt(100, 50) };
            assert!(item.hit(pt(0, 50)) || item.hit(pt(50, 50)), "{kind:?}");
            assert!(!item.hit(pt(50, 90)), "{kind:?}");
        }
    }

    #[test]
    fn guides_snap_ink_to_their_edges() {
        let ruler = Guide::Ruler { x: 300.0, y: 300.0, degrees: 0.0 };
        let snap = ruler.snap_at(pt(310, 345), 10.0).unwrap();
        let p = ruler.apply(snap, pt(400, 500));
        assert_eq!((p.x, p.y), (400, 340));
        assert!(ruler.snap_at(pt(310, 300), 10.0).is_none() && ruler.contains(pt(310, 300)));
        let round = Guide::Protractor { x: 0.0, y: 0.0, radius: 100.0 };
        let p = round.apply(round.snap_at(pt(105, 0), 10.0).unwrap(), pt(0, 250));
        assert_eq!((p.x, p.y), (0, 100));
    }

    #[test]
    fn view_fits_zooms_and_clamps_pan() {
        let area = RECT { left: 0, top: 100, right: 1020, bottom: 620 };
        let (r, k) = view_rect(area, 2000, 1000, None, &mut (500, 500));
        assert_eq!((r.right - r.left, r.bottom - r.top, k), (1000, 500, 0.5));
        let (r, _) = view_rect(area, 100, 50, None, &mut (0, 0));
        assert_eq!((r.right - r.left, r.top), (100, 110));
        let mut pan = (9999, -9999);
        let (r, _) = view_rect(area, 1000, 500, Some(2.0), &mut pan);
        assert_eq!((pan, r.left), ((500, -250), 10));
    }
}
