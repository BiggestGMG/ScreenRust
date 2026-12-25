//! Where every button goes, for any window size. Bars wrap onto a second row, the least
//! used buttons then move into More, and the tool rail shrinks to icons.
use crate::*;
use windows_sys::Win32::Foundation::RECT;

/// (button, logical width). Id 0 is a group gap.
type Row = &'static [(i32, i32)];
/// Buttons packed from the left, buttons packed from the right, and what may move into More
/// (first goes first).
struct Line {
    left: Row,
    right: Row,
}
struct Bar {
    lines: &'static [Line],
    drop: &'static [i32],
}

const HEADER: Bar = Bar {
    lines: &[Line {
        left: &[(TAB_SHOTS, 92), (GALLERY, 70), (TAB_VIDEO, 60), (0, 8), (NEW, 90), (0, 4), (MODE, 116), (DELAY, 104)],
        right: &[(OPEN, 58), (SAVE, 72), (COPY, 58), (SHARE, 62), (MORE, 60)],
    }],
    drop: &[SHARE, OPEN, SAVE, COPY, DELAY, MODE],
};
const GALLERY_HEADER: Bar = Bar {
    lines: &[Line {
        left: &[(TAB_SHOTS, 92), (GALLERY, 70), (TAB_VIDEO, 60), (0, 8), (NEW, 90)],
        right: &[(SEARCH, 104), (SORT, 104), (MORE, 60)],
    }],
    drop: &[SORT, SEARCH],
};
const FOOTER: Bar = Bar {
    lines: &[Line {
        left: &[(AUTOCOPY, 112), (AUTOSAVE, 112)],
        right: &[(UNDO, 54), (REDO, 54), (0, 6), (ZOOM_OUT, 28), (ZOOM, 54), (ZOOM_IN, 28)],
    }],
    drop: &[ZOOM_OUT, ZOOM_IN, ZOOM, REDO, UNDO, AUTOSAVE, AUTOCOPY],
};
/// Recording on the first line; what to record, and which clips to show, on the second.
const VIDEO_HEADER: Bar = Bar {
    lines: &[
        Line {
            left: &[(TAB_SHOTS, 92), (GALLERY, 70), (TAB_VIDEO, 60), (0, 8), (REC, 100), (REPLAY, 92)],
            right: &[(MORE, 60)],
        },
        Line {
            left: &[(TARGET, 132), (LENGTH, 100), (RESOLUTION, 82), (RATE, 88), (0, 4), (SOUND, 88), (MIC, 72)],
            right: &[(SEARCH, 104), (SORT, 104), (FILTER, 116)],
        },
    ],
    drop: &[FILTER, SORT, SEARCH, RATE, RESOLUTION, MIC, SOUND, LENGTH, TARGET],
};
const TRIM_HEADER: Bar = Bar {
    lines: &[Line {
        left: &[(TAB_SHOTS, 92), (GALLERY, 70), (TAB_VIDEO, 60), (0, 8), (REC, 100), (REPLAY, 92)],
        right: &[(MORE, 60)],
    }],
    drop: &[],
};
const NO_FOOTER: Bar = Bar { lines: &[], drop: &[] };
/// The player before Trim is pressed.
const WATCH_FOOTER: Bar = Bar {
    lines: &[Line {
        left: &[(TRIM_CANCEL, 60), (0, 6), (PLAY_PAUSE, 66), (STEP, 52), (VOLUME, 60), (MUTE, 68)],
        right: &[(TRIM, 60)],
    }],
    drop: &[STEP, VOLUME, MUTE],
};
const TRIM_FOOTER: Bar = Bar {
    lines: &[Line {
        left: &[
            (TRIM_CANCEL, 60), (0, 6), (PLAY_PAUSE, 66), (STEP, 52), (VOLUME, 60), (MUTE, 68), (0, 6), (TRIM_CUT, 72),
            (TRIM_UNDO, 82), (CAPTION, 76), (GIF, 48), (0, 6), (TRIM_SOUND, 104),
        ],
        right: &[(TRIM_SAVE, 112)],
    }],
    drop: &[STEP, VOLUME, MUTE, GIF, CAPTION, TRIM_SOUND],
};
pub const TOOLS: [i32; 9] = [PEN, PENCIL, HIGHLIGHT, ERASER, SHAPES, COLOR, SIZE, GUIDES, CROP];
/// What can be done with the chosen clips or screenshots, in groups. Id 0 is a gap.
const VIDEO_ACTIONS: &[i32] =
    &[PLAY, STAR, RENAME, 0, COPY_FILE, UPLOAD, 0, MUTE_CLIP, COMPRESS, MERGE, 0, DELETE, 0, VIDEO_FOLDER];
const GALLERY_ACTIONS: &[i32] = &[PLAY, STAR, RENAME, 0, COPY_FILE, UPLOAD, 0, DELETE, 0, VIDEO_FOLDER];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Gallery,
    Shots,
    Video,
    Watch,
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
        Page::Gallery => (&GALLERY_HEADER, &NO_FOOTER),
        Page::Shots => (&HEADER, &FOOTER),
        Page::Video => (&VIDEO_HEADER, &NO_FOOTER),
        Page::Watch => (&TRIM_HEADER, &WATCH_FOOTER),
        Page::Trim => (&TRIM_HEADER, &TRIM_FOOTER),
    }
}

pub fn all_buttons() -> impl Iterator<Item = i32> {
    let mut ids: Vec<i32> = [&HEADER, &FOOTER, &VIDEO_HEADER, &TRIM_HEADER, &WATCH_FOOTER, &TRIM_FOOTER, &GALLERY_HEADER]
        .into_iter()
        .flat_map(|b| b.lines)
        .flat_map(|l| l.left.iter().chain(l.right).map(|c| c.0))
        .chain(TOOLS)
        .chain(VIDEO_ACTIONS.iter().copied())
        .filter(|&id| id != 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
}

/// (button, row, x, width) for one line, and how many rows it took.
fn flow(bar: &Line, width: i32, dpi: i32, hidden: &[i32]) -> (Vec<(i32, i32, i32, i32)>, i32) {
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
        let (mut placed, mut rows) = (Vec::new(), 0);
        for line in bar.lines {
            let (buttons, took) = flow(line, width, dpi, hidden);
            placed.extend(buttons.into_iter().map(|(id, row, x, w)| (id, row + rows, x, w)));
            rows += took;
        }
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
    let row = px(36);
    layout.top = top_rows * row + px(10);
    layout.bottom = bottom_rows * row + px(6);
    for (id, r, x, w) in top {
        let y = px(8) + r * row;
        layout.buttons.push((id, RECT { left: x, top: y, right: x + w, bottom: y + px(30) }));
    }
    for (id, r, x, w) in bottom {
        let y = client.bottom - layout.bottom + px(4) + r * row;
        layout.buttons.push((id, RECT { left: x, top: y, right: x + w, bottom: y + px(28) }));
    }
    match page {
        Page::Shots => rail(&mut layout, client, dpi),
        Page::Video => actions(&mut layout, client, dpi, VIDEO_ACTIONS),
        Page::Gallery => actions(&mut layout, client, dpi, GALLERY_ACTIONS),
        Page::Watch | Page::Trim => {}
    }
    layout
}

/// The list of actions down the left side.
fn actions(layout: &mut Layout, client: RECT, dpi: i32, ids: &[i32]) {
    let px = |v: i32| v * dpi / 96;
    let avail = client.bottom - layout.top - layout.bottom - px(8);
    let count = ids.iter().filter(|&&id| id != 0).count() as i32;
    let gaps = ids.len() as i32 - count;
    // On a short window the gaps go first, then the rows get lower, then the rest moves into More.
    let gap = if avail >= count * px(32) + gaps * px(12) { px(12) } else { 0 };
    let step = (avail / count).clamp(px(22), px(32));
    let (width, mut y) = (px(124), layout.top + px(8));
    for &id in ids {
        if id == 0 {
            y += gap;
        } else if y + step > client.bottom - layout.bottom {
            layout.hidden.push(id);
        } else {
            layout.buttons.push((id, RECT { left: px(6), top: y, right: px(6) + width, bottom: y + step - px(2).min(step / 6) }));
            y += step;
        }
    }
    layout.rail = width + px(12);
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
                for page in [Page::Shots, Page::Video, Page::Watch, Page::Trim, Page::Gallery] {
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
    fn video_actions_fit_at_every_interface_size() {
        // The interface size multiplies the Windows scale, and the window minimum does not grow with it.
        for scale in [96, 120, 144, 168, 192] {
            for (w, h) in [(584, 380), (900, 600), (1400, 800)] {
                let client = RECT { left: 0, top: 0, right: w, bottom: h };
                let all = compute(client, scale, Page::Video);
                for id in VIDEO_ACTIONS {
                    if let Some((_, r)) = all.buttons.iter().find(|b| b.0 == *id) {
                        assert!(r.top >= 0 && r.bottom <= client.bottom, "button {id} off a {w}x{h} window at {scale}");
                    }
                }
            }
        }
    }

    #[test]
    fn wide_windows_hide_nothing() {
        let client = RECT { left: 0, top: 0, right: 1400, bottom: 800 };
        for page in [Page::Shots, Page::Video, Page::Watch, Page::Trim, Page::Gallery] {
            let layout = compute(client, 96, page);
            assert!(layout.hidden.is_empty());
            assert_eq!(layout.top, if page == Page::Video { 82 } else { 46 });
        }
    }
}
