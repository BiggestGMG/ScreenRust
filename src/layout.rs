//! Where every button goes, for any window size. Bars wrap onto a second row, the least
//! used buttons then move into More, and the tool rail shrinks to icons.
use crate::*;
use windows_sys::Win32::Foundation::RECT;

/// (button, logical width). Id 0 is a group gap.
type Row = &'static [(i32, i32)];
/// Buttons packed from the left, buttons packed from the right, and what may move into More
/// (first goes first).
struct Bar {
    left: Row,
    right: Row,
    drop: &'static [i32],
}

const HEADER: Bar = Bar {
    left: &[(TAB_SHOTS, 96), (TAB_VIDEO, 70), (0, 8), (NEW, 100), (0, 4), (MODE, 128), (DELAY, 118)],
    right: &[(GALLERY, 80), (OPEN, 62), (SAVE, 78), (COPY, 62), (SHARE, 66), (MORE, 64)],
    drop: &[SHARE, OPEN, SAVE, COPY, DELAY, MODE],
};
const GALLERY_HEADER: Bar = Bar {
    left: &[(TAB_SHOTS, 96), (TAB_VIDEO, 70), (0, 8), (NEW, 100)],
    right: &[(GALLERY, 80), (MORE, 64)],
    drop: &[],
};
const GALLERY_FOOTER: Bar = Bar {
    left: &[(SEARCH, 96), (SORT, 104)],
    right: &[(PLAY, 66), (COPY_FILE, 86), (STAR, 64), (RENAME, 76), (UPLOAD, 72), (DELETE, 70), (VIDEO_FOLDER, 100)],
    drop: &[VIDEO_FOLDER, RENAME, UPLOAD, SORT, SEARCH],
};
const FOOTER: Bar = Bar {
    left: &[(AUTOCOPY, 118), (AUTOSAVE, 118)],
    right: &[(UNDO, 60), (REDO, 60), (0, 6), (ZOOM_OUT, 30), (ZOOM, 60), (ZOOM_IN, 30)],
    drop: &[ZOOM_OUT, ZOOM_IN, ZOOM, REDO, UNDO, AUTOSAVE, AUTOCOPY],
};
const VIDEO_HEADER: Bar = Bar {
    left: &[
        (TAB_SHOTS, 96), (TAB_VIDEO, 70), (0, 8), (REC, 108), (REPLAY, 92), (0, 4), (TARGET, 140), (LENGTH, 122),
        (RESOLUTION, 92), (RATE, 92), (FILTER, 124),
    ],
    right: &[(MORE, 64)],
    drop: &[FILTER, RATE, RESOLUTION, LENGTH, TARGET],
};
const VIDEO_FOOTER: Bar = Bar {
    left: &[(SOUND, 92), (MIC, 76), (0, 8), (SEARCH, 96), (SORT, 104)],
    right: &[
        (PLAY, 66), (COPY_FILE, 86), (STAR, 64), (RENAME, 76), (MERGE, 76), (COMPRESS, 104), (UPLOAD, 72), (DELETE, 70),
        (VIDEO_FOLDER, 100),
    ],
    drop: &[VIDEO_FOLDER, RENAME, MERGE, UPLOAD, COMPRESS, STAR, COPY_FILE, MIC, SOUND, SORT, SEARCH],
};
const TRIM_FOOTER: Bar = Bar {
    left: &[
        (TRIM_CANCEL, 80), (PLAY_PAUSE, 80), (TRIM_CUT, 90), (TRIM_UNDO, 90), (VOLUME, 76), (SPEED, 60), (STEP, 60),
        (GIF, 60), (CAPTION, 84),
    ],
    right: &[(TRIM_SAVE, 140)],
    drop: &[STEP, SPEED, VOLUME, GIF, CAPTION],
};
pub const TOOLS: [i32; 9] = [PEN, PENCIL, HIGHLIGHT, ERASER, SHAPES, COLOR, SIZE, GUIDES, CROP];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Gallery,
    Shots,
    Video,
    Trim,
}

#[derive(Default)]
pub struct Layout {
    pub buttons: Vec<(i32, RECT)>,
    /// Heights of the bars and width of the tool rail, in pixels.
    pub top: i32,
    pub bottom: i32,
    pub rail: i32,
    /// Buttons that did not fit; More offers them.
    pub hidden: Vec<i32>,
}

fn bars(page: Page) -> (&'static Bar, &'static Bar) {
    match page {
        Page::Gallery => (&GALLERY_HEADER, &GALLERY_FOOTER),
        Page::Shots => (&HEADER, &FOOTER),
        Page::Video => (&VIDEO_HEADER, &VIDEO_FOOTER),
        Page::Trim => (&VIDEO_HEADER, &TRIM_FOOTER),
    }
}

pub fn all_buttons() -> impl Iterator<Item = i32> {
    let mut ids: Vec<i32> = [&HEADER, &FOOTER, &VIDEO_HEADER, &VIDEO_FOOTER, &TRIM_FOOTER, &GALLERY_HEADER, &GALLERY_FOOTER]
        .into_iter()
        .flat_map(|b| b.left.iter().chain(b.right).map(|c| c.0))
        .filter(|&id| id != 0)
        .chain(TOOLS)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
}

/// (button, row, x, width) for one bar, and how many rows it took.
fn flow(bar: &Bar, width: i32, dpi: i32, hidden: &[i32]) -> (Vec<(i32, i32, i32, i32)>, i32) {
    let px = |v: i32| v * dpi / 96;
    let (margin, gap) = (px(10), px(5));
    let room = width - margin;
    let shown = |r: Row| r.iter().filter(|c| c.0 == 0 || !hidden.contains(&c.0));
    let (mut out, mut row, mut x) = (Vec::new(), 0, margin);
    let place = |id: i32, w: i32, row: &mut i32, x: &mut i32, out: &mut Vec<(i32, i32, i32, i32)>| {
        let w = w.min(room - margin);
        if *x + w > room && *x > margin {
            *row += 1;
            *x = margin;
        }
        out.push((id, *row, *x, w));
        *x += w + gap;
    };
    for &(id, w) in shown(bar.left) {
        if id == 0 {
            if x > margin {
                x += px(w);
            }
        } else {
            place(id, px(w), &mut row, &mut x, &mut out);
        }
    }
    let total: i32 = shown(bar.right).map(|c| px(c.1) + if c.0 == 0 { 0 } else { gap }).sum::<i32>() - gap;
    if total > 0 {
        // The right-hand group stays together at the right edge when it can.
        if x + total > room {
            if x > margin {
                row += 1;
            }
            x = margin;
        }
        if total <= room - margin {
            x = (room - total).max(x);
        }
        for &(id, w) in shown(bar.right) {
            if id == 0 {
                x += px(w);
            } else {
                place(id, px(w), &mut row, &mut x, &mut out);
            }
        }
    }
    let rows = out.iter().map(|b| b.1 + 1).max().unwrap_or(0);
    (out, rows)
}

fn fit(bar: &Bar, width: i32, dpi: i32, hidden: &mut Vec<i32>) -> (Vec<(i32, i32, i32, i32)>, i32) {
    let mut candidates = bar.drop.iter();
    loop {
        let (placed, rows) = flow(bar, width, dpi, hidden);
        if rows <= 2 {
            return (placed, rows);
        }
        match candidates.next() {
            Some(&id) => hidden.push(id),
            None => return (placed, rows),
        }
    }
}

pub fn compute(client: RECT, dpi: i32, page: Page) -> Layout {
    let px = |v: i32| v * dpi / 96;
    let (header, footer) = bars(page);
    let mut layout = Layout::default();
    let (top, top_rows) = fit(header, client.right, dpi, &mut layout.hidden);
    let (bottom, bottom_rows) = fit(footer, client.right, dpi, &mut layout.hidden);
    let row = px(40);
    layout.top = top_rows * row + px(14);
    layout.bottom = bottom_rows * row + px(8);
    for (id, r, x, w) in top {
        let y = px(10) + r * row;
        layout.buttons.push((id, RECT { left: x, top: y, right: x + w, bottom: y + px(34) }));
    }
    for (id, r, x, w) in bottom {
        let y = client.bottom - layout.bottom + px(8) + r * row;
        layout.buttons.push((id, RECT { left: x, top: y, right: x + w, bottom: y + px(32) }));
    }
    if page == Page::Shots {
        rail(&mut layout, client, dpi);
    }
    layout
}

/// Full buttons with captions if they fit, else icons in one column, else icons in two.
fn rail(layout: &mut Layout, client: RECT, dpi: i32) {
    let px = |v: i32| v * dpi / 96;
    let avail = client.bottom - layout.top - layout.bottom - px(8);
    let count = TOOLS.len() as i32;
    let (columns, step, width) = if avail >= count * px(52) + px(16) {
        (1, px(52), px(68))
    } else if avail >= count * px(34) {
        (1, (avail / count).min(px(40)), px(36))
    } else {
        (2, (avail / ((count + 1) / 2)).clamp(px(18), px(40)), px(34))
    };
    let full = step == px(52);
    layout.rail = columns * (width + px(4)) + px(8);
    for (i, id) in TOOLS.into_iter().enumerate() {
        let i = i as i32;
        // A little extra air separates drawing tools, their options, and the rest.
        let air = if !full { 0 } else if i >= 7 { px(16) } else if i >= 5 { px(8) } else { 0 };
        let x = px(6) + (i % columns) * (width + px(4));
        let y = layout.top + px(8) + (i / columns) * step + air;
        layout.buttons.push((id, RECT { left: x, top: y, right: x + width, bottom: y + step - px(4).min(step / 6) }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_overlaps_or_leaves_the_window_at_any_size() {
        for dpi in [72, 96, 120, 144, 168, 192] {
            // The smallest client area the window allows, at this Windows scale, and larger.
            let windows_scale = dpi.clamp(96, 192);
            for (w, h) in [(584, 380), (700, 500), (860, 600), (1100, 700), (1900, 1000)] {
                let client = RECT { left: 0, top: 0, right: w * windows_scale / 96, bottom: h * windows_scale / 96 };
                for page in [Page::Shots, Page::Video, Page::Trim, Page::Gallery] {
                    let all = compute(client, dpi, page);
                    for (i, (a, r)) in all.buttons.iter().enumerate() {
                        let inside = r.left >= 0 && r.top >= 0 && r.right <= client.right && r.bottom <= client.bottom;
                        assert!(inside, "button {a} off a {w}x{h} window at {dpi} on {page:?}");
                        for (b, q) in &all.buttons[i + 1..] {
                            let apart = r.right <= q.left || q.right <= r.left || r.bottom <= q.top || q.bottom <= r.top;
                            assert!(apart, "buttons {a} and {b} overlap: {w}x{h} at {dpi} on {page:?}");
                        }
                    }
                    for keep in [MORE, TAB_SHOTS, TAB_VIDEO] {
                        assert!(all.buttons.iter().any(|b| b.0 == keep));
                    }
                }
            }
        }
    }

    #[test]
    fn wide_windows_hide_nothing() {
        let client = RECT { left: 0, top: 0, right: 1400, bottom: 800 };
        for page in [Page::Shots, Page::Video, Page::Trim, Page::Gallery] {
            let layout = compute(client, 96, page);
            assert!(layout.hidden.is_empty());
            assert_eq!(layout.top, 54);
        }
    }
}
