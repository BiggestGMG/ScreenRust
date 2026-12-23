#![windows_subsystem = "windows"]
//! ScreenRust: Snipping Tool and Snip & Sketch, small and fast.
mod canvas;
mod dialog;
mod doc;
mod encoder;
mod gfx;
mod gif;
mod gpu;
mod hotkey;
mod input;
mod layout;
mod library;
mod media;
mod overlay;
mod pointer;
mod player;
mod popup;
mod record;
#[cfg(test)]
mod bench;
mod shader;
mod settings;
mod share;
mod tray;
mod ui;
mod update;
mod video;
mod writer;

use canvas::Drag;
use layout::{Page, all_buttons};
use doc::{COLORS, Doc, Guide, Ink, Item, SIZES, ShapeKind, Snap};
use gfx::{Bitmap, wide};
use settings::{DELAYS, MODES, Settings};
use std::{cell::RefCell, mem::zeroed, path::Path, path::PathBuf, ptr::null, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*, Graphics::Dwm::*, Graphics::Gdi::*, System::Com::*, System::DataExchange::COPYDATASTRUCT, System::LibraryLoader::GetModuleHandleW,
    System::LibraryLoader::GetProcAddress, System::LibraryLoader::LoadLibraryW,
    System::SystemInformation::GetLocalTime, UI::Controls::DRAWITEMSTRUCT, UI::Controls::Dialogs::*, UI::HiDpi::*,
    UI::Input::KeyboardAndMouse::*, UI::Shell::*, UI::WindowsAndMessaging::*,
};

// Toolbar buttons.
const NEW: i32 = 100;
const MODE: i32 = 101;
const DELAY: i32 = 102;
const COPY: i32 = 103;
const SAVE: i32 = 104;
const AUTOCOPY: i32 = 107;
const AUTOSAVE: i32 = 108;
pub const PEN: i32 = 109;
pub const HIGHLIGHT: i32 = 110;
pub const ERASER: i32 = 111;
const COLOR: i32 = 112;
const SIZE: i32 = 113;
const UNDO: i32 = 114;
pub const PENCIL: i32 = 116;
pub const SHAPES: i32 = 117;
pub const CROP: i32 = 118;
const GUIDES: i32 = 119;
const OPEN: i32 = 120;
const SHARE: i32 = 121;
const MORE: i32 = 122;
const REDO: i32 = 123;
const ZOOM_OUT: i32 = 124;
const ZOOM: i32 = 125;
const ZOOM_IN: i32 = 126;
// Both pages, then the Video page.
const TAB_SHOTS: i32 = 140;
const TAB_VIDEO: i32 = 141;
const REC: i32 = 142;
const REPLAY: i32 = 143;
const LENGTH: i32 = 144;
const RESOLUTION: i32 = 145;
const RATE: i32 = 157;
const SOUND: i32 = 146;
const MIC: i32 = 147;
const PLAY: i32 = 148;
const COPY_FILE: i32 = 149;
const TRIM: i32 = 150;
const COMPRESS: i32 = 151;
const STAR: i32 = 158;
const RENAME: i32 = 159;
const TARGET: i32 = 160;
const FILTER: i32 = 161;
const PLAY_PAUSE: i32 = 162;
const GALLERY: i32 = 163;
const CLIP_SOUND: i32 = 222;
const APP_SOUND: i32 = 223;
const TALK: i32 = 224;
const TALK_SHORTCUT: i32 = 225;
const MUTE_SHORTCUT: i32 = 226;
const GAME_VOLUME: i32 = 440; // + index into VOLUMES
const MIC_VOLUME: i32 = 450;
const VOLUMES: [u32; 7] = [0, 25, 50, 75, 100, 150, 200];
const UPLOAD: i32 = 152;
const DELETE: i32 = 153;
const VIDEO_FOLDER: i32 = 154;
const TRIM_CANCEL: i32 = 155;
const TRIM_SAVE: i32 = 156;
const TRIM_CUT: i32 = 170;
const TRIM_UNDO: i32 = 171;
const CLIP_SHORTCUT: i32 = 212;
const RECORD_SHORTCUT: i32 = 213;
const SAVE_CLIP: i32 = 214;
const TOGGLE_RECORD: i32 = 215;
const AUTOCLEAN: i32 = 216;
const AUTOSTART: i32 = 217;
const SHOTS_DIR: i32 = 218;
const VIDEOS_DIR: i32 = 219;
const BACKUP_DIR: i32 = 220;
const BACKUP_OFF: i32 = 221;
const MONITOR: i32 = 400; // + monitor index
const LIMIT: i32 = 420; // + index into LIMITS
const LIMITS: [usize; 5] = [10, 25, 50, 100, 200];
// Menu-only commands.
const PRINT: i32 = 200;
const FOLDER: i32 = 201;
const OPEN_WITH: i32 = 202;
const CLEAR: i32 = 203;
const ASK: i32 = 204;
const OUTLINE: i32 = 205;
const NOTIFY: i32 = 206;
const TRAY: i32 = 207;
const STARTUP: i32 = 208;
const SHORTCUT: i32 = 209;
const EXIT: i32 = 210;
const SHOW: i32 = 211;
const OUTLINE_COLOR: i32 = 300; // + colour index

// Logical pixels.
const MIN_WIDTH: i32 = 600;
const MIN_HEIGHT: i32 = 420;
const INTERFACE: i32 = 460; // + index into INTERFACE_SIZES
const INTERFACE_SIZES: [u32; 7] = [75, 90, 100, 110, 125, 150, 175];
const EXACT: i32 = 227;
const FAVOR: i32 = 228;
const BADGE: i32 = 229;
const BORDER: i32 = 251;
const FULLSCREEN: i32 = 230;
const CODEC: i32 = 231; // + index into video::CODECS
const QUALITY: i32 = 234; // + index into video::QUALITY_NAMES
const UPLOAD_SETUP: i32 = 237;
const MERGE: i32 = 238;
const SEPARATE_MIC: i32 = 239;
const GIF: i32 = 241;
const CAPTION: i32 = 242;
const CHECK_UPDATE: i32 = 243;
const AUTO_UPDATE: i32 = 244;
const SEARCH: i32 = 245;
const SORT: i32 = 246;
const VOLUME: i32 = 247;
const SPEED: i32 = 248;
const STEP: i32 = 249;
const COUNTDOWN: i32 = 250;
const TRIM_SOUND: i32 = 252;
const MUTE_CLIP: i32 = 253;
const AUTO_SEND: i32 = 254;
const BATCH_CLIP: i32 = 255;
const COPY_LINKS: i32 = 256;
const COPY_BATCH: i32 = 257;
const NEW_BATCH: i32 = 258;
const WEBHOOK_LIMIT: i32 = 470; // + index into video::WEBHOOK_LIMITS

pub struct App {
    pub settings: Settings,
    pub main: HWND,
    pub scale: i32, // DPI, times the chosen interface size
    pub dpi: i32,   // what Windows reports
    pub layout: layout::Layout,
    pub back: Option<Bitmap>, // the window's off-screen frame, reused
    pub doc: Option<Doc>,
    pub view: Option<Bitmap>, // the rendered doc
    pub tool: i32,
    // Remembered per tool: pen, pencil, highlighter, shapes.
    pub colors: [usize; 4],
    pub sizes: [usize; 4],
    pub shape: ShapeKind,
    pub fill: Option<usize>,
    pub selected: Option<usize>,
    pub cropping: Option<RECT>,
    pub guide: Option<Guide>,
    pub zoom: Option<f64>, // None fits the window
    pub pan: (i32, i32),
    pub drag: Drag,
    dirty: bool,
    auto_path: Option<PathBuf>, // this snip's file in ScreenRust
    busy: bool,                 // between "New" and the overlay closing
    from_shortcut: bool,
    was_visible: bool,
    pub snip: Option<overlay::Snip>,
    pub video: video::State,
    rebinding: usize, // which shortcut is being recorded
    pub fullscreen: bool, // no bars, the window covers the screen
    saved_style: u32,     // window style before fullscreen
    saved_place: Option<WINDOWPLACEMENT>, // where the window was before fullscreen
    pub volume: u32,      // player volume, percent
    pub speed: f32,       // player speed
}

impl App {
    /// A grid of files is showing: videos, or the screenshot gallery.
    pub fn library(&self) -> bool {
        self.settings.video || self.video.gallery
    }

    fn slot(&self) -> usize {
        match self.tool {
            PENCIL => 1,
            HIGHLIGHT => 2,
            SHAPES => 3,
            _ => 0,
        }
    }

    pub fn begin_stroke(&mut self, p: POINT, snap: Option<Snap>) -> bool {
        let slot = self.slot();
        let Some(d) = &mut self.doc else { return false };
        let (ink, width) = match slot {
            1 => (Ink::Pencil, SIZES[self.sizes[1]] as f32),
            2 => (Ink::Highlighter, SIZES[self.sizes[2]] as f32 * 3.0),
            _ => (Ink::Pen, SIZES[self.sizes[0]] as f32),
        };
        let mut argb = COLORS[self.colors[slot]].1;
        if ink == Ink::Highlighter {
            argb = argb & 0x00FF_FFFF | 0x6600_0000; // see-through
        }
        d.checkpoint();
        d.items.push(Item::Stroke { ink, argb, width, pts: vec![p] });
        self.drag = Drag::Ink(snap);
        true
    }

    /// Remove whatever is under `p`. One undo step per gesture.
    pub fn erase(&mut self, p: POINT) -> bool {
        let Some(d) = &mut self.doc else { return false };
        if !d.items.iter().any(|i| i.hit(p)) {
            return false;
        }
        if let Drag::Erase { saved: false } = self.drag {
            d.checkpoint();
            self.drag = Drag::Erase { saved: true };
        }
        d.items.retain(|i| !i.hit(p));
        self.selected = None;
        true
    }
}

fn new_app() -> App {
    App {
        settings: Settings::parse(""), main: null_mut(), scale: 96, dpi: 96, layout: layout::Layout::default(), back: None, doc: None, view: None, tool: PEN,
        colors: [3, 0, 5, 3], sizes: [2, 2, 3, 2], shape: ShapeKind::Rect, fill: None, selected: None,
        cropping: None, guide: None, zoom: None, pan: (0, 0), drag: Drag::None, dirty: false,
        auto_path: None, busy: false, from_shortcut: false, was_visible: true, snip: None, video: video::State::default(), rebinding: 0,
        fullscreen: false, saved_style: 0, saved_place: None, volume: 100, speed: 1.0,
    }
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(new_app());
}

// Never call a Win32 function that sends messages from inside this closure.
pub fn app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with(|a| f(&mut a.borrow_mut()))
}

pub fn px(v: i32) -> i32 {
    v * app(|a| a.scale) / 96
}

pub fn point(lp: LPARAM) -> POINT {
    POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 }
}

/// The icon stored in the exe by tools/set_icon.py, or the plain Windows one.
pub fn app_icon() -> HICON {
    unsafe {
        let own = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1)); // resource id 1
        if own.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { own }
    }
}

fn window() -> HWND {
    app(|a| a.main)
}

pub fn message(text: &str, flags: u32) -> i32 {
    dialog::message(text, flags)
}

pub fn known_folder(id: &windows_sys::core::GUID) -> PathBuf {
    unsafe {
        let mut p = null_mut();
        let mut dir = PathBuf::new();
        // Known-folder lookup follows OneDrive or a moved folder.
        if SHGetKnownFolderPath(id, 0, null_mut(), &mut p) >= 0 {
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            dir = PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
        }
        CoTaskMemFree(p.cast());
        dir
    }
}

fn new_file_name() -> String {
    let mut t: SYSTEMTIME = unsafe { zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!(
        "Snip_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}-{:03}.png",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

fn current() -> Option<Bitmap> {
    app(|a| a.view.as_ref().map(Bitmap::copy))
}

fn copy_current() {
    if let Some(img) = current()
        && !gfx::to_clipboard(window(), &img)
    {
        message("The clipboard is in use by another program. Try Copy again.", MB_ICONWARNING);
    }
}

fn auto_save() {
    let Some(img) = current() else { return };
    let dir = library::screenshots();
    // Annotating rewrites the same file instead of adding one per stroke.
    let path = app(|a| a.auto_path.get_or_insert_with(|| dir.join(new_file_name())).clone());
    app(|a| a.dirty = false);
    writer::save(window(), img, path);
}

/// Push the current snip to the clipboard and the ScreenRust folder, as toggled.
pub fn sync() {
    let s = app(|a| a.settings);
    if s.copy {
        copy_current();
    }
    if s.save {
        auto_save();
    }
}

fn dialog_path(save: bool) -> Option<(PathBuf, u32)> {
    let dir = library::screenshots();
    let _ = std::fs::create_dir_all(&dir); // the dialog falls back to its own default
    let dir_w = wide(&dir.to_string_lossy());
    let filter = wide(if save {
        "PNG image\0*.png\0JPEG image\0*.jpg\0GIF image\0*.gif\0"
    } else {
        "Images\0*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.tif;*.tiff\0All files\0*.*\0"
    });
    let mut file = [0u16; 1024];
    if save {
        let name = wide(&new_file_name());
        file[..name.len()].copy_from_slice(&name);
    }
    let mut ofn: OPENFILENAMEW = unsafe { zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = window();
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrInitialDir = dir_w.as_ptr();
    ofn.Flags = OFN_NOCHANGEDIR | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST };
    let chosen = unsafe { if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) } };
    let len = file.iter().position(|&c| c == 0).unwrap_or(0);
    (chosen != 0).then(|| (PathBuf::from(String::from_utf16_lossy(&file[..len])), ofn.nFilterIndex))
}

/// Ask for a file name. Returns false if the user cancelled or the write failed.
fn save_as() -> bool {
    let Some(img) = current() else { return false };
    let Some((mut path, filter)) = dialog_path(true) else { return false };
    let known = path.extension().is_some_and(|e| {
        ["png", "jpg", "jpeg", "gif"].iter().any(|k| e.eq_ignore_ascii_case(k))
    });
    if !known {
        let ext = ["png", "jpg", "gif"][(filter.clamp(1, 3) - 1) as usize];
        path.as_mut_os_string().push(format!(".{ext}"));
    }
    match gfx::save(&img, &path) {
        Ok(()) => {
            app(|a| a.dirty = false);
            true
        }
        Err(e) => {
            message(&e, MB_ICONERROR);
            false
        }
    }
}

static ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True when it is fine to throw the current snip away.
fn may_discard() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if !app(|a| a.dirty && a.settings.ask) {
        return true;
    }
    if ASKING.swap(true, Relaxed) {
        // The shortcut was pressed again with the question open: that means "discard".
        // The question that is already open then returns No, and its caller starts the new snip.
        unsafe {
            let open = FindWindowW(wide("#32770").as_ptr(), wide("ScreenRust").as_ptr());
            PostMessageW(open, WM_COMMAND, IDNO as usize, 0);
        }
        return false;
    }
    let answer = message("Do you want to save changes to the snip?", MB_YESNOCANCEL | MB_ICONQUESTION);
    ASKING.store(false, Relaxed);
    match answer {
        IDYES => save_as(),
        IDNO => true,
        _ => false,
    }
}

/// Write the snip to a temporary file for printing, sharing or "Open with".
fn temp_copy() -> Option<PathBuf> {
    let img = current()?;
    let path = std::env::temp_dir().join("screenrust-snip.png");
    match gfx::save(&img, &path) {
        Ok(()) => Some(path),
        Err(e) => {
            message(&e, MB_ICONERROR);
            None
        }
    }
}

pub fn shell(verb: &str, path: &Path) {
    let file = wide(&path.to_string_lossy());
    unsafe { ShellExecuteW(window(), wide(verb).as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

fn open_with() {
    let Some(path) = temp_copy() else { return };
    let file = wide(&path.to_string_lossy());
    let info = OPENASINFO { pcszFile: file.as_ptr(), pcszClass: null(), oaifInFlags: OAIF_EXEC };
    unsafe { SHOpenWithDialog(window(), &info) };
}

fn set_title(text: &str) {
    let main = window();
    unsafe { SetWindowTextW(main, wide(text).as_ptr()) };
}

pub fn repaint() {
    let main = window();
    unsafe { InvalidateRect(main, null(), 0) };
}

/// The document changed: draw it again and remember it is unsaved.
pub fn changed() {
    app(|a| {
        a.view = a.doc.as_ref().map(Doc::render);
        a.dirty = a.doc.is_some();
    });
    update_enabled();
    repaint();
}

/// Put a new image in the editor.
fn load_image(img: Bitmap) {
    app(|a| {
        a.doc = Some(Doc::new(img));
        a.view = a.doc.as_ref().map(Doc::render);
        a.selected = None;
        a.cropping = None;
        a.guide = None;
        a.zoom = None;
        a.pan = (0, 0);
        a.drag = Drag::None;
        a.auto_path = None;
        a.dirty = false;
    });
    update_enabled();
    redraw_all();
}

fn open_path(path: &Path) {
    if !may_discard() {
        return;
    }
    match gfx::load(path) {
        Ok(img) => {
            load_image(img);
            set_title(&format!("ScreenRust - {}", path.file_name().unwrap_or_default().to_string_lossy()));
            show_window();
        }
        Err(e) => {
            message(&e, MB_ICONERROR);
        }
    }
}

fn new_snip(from_shortcut: bool) {
    if app(|a| a.busy) || !may_discard() {
        return;
    }
    let (main, delay) = app(|a| {
        a.busy = true;
        a.from_shortcut = from_shortcut;
        a.was_visible = unsafe { IsWindowVisible(a.main) } != 0;
        (a.main, a.settings.delay)
    });
    unsafe {
        let on_screen = IsWindowVisible(main) != 0 && IsIconic(main) == 0;
        ShowWindow(main, SW_HIDE);
        if on_screen {
            // Two composed frames and the window is gone from the screen.
            DwmFlush();
            DwmFlush();
        }
        if delay == 0 {
            PostMessageW(main, WM_TIMER, 1, 0);
        } else {
            SetTimer(main, 1, delay as u32 * 1000, None);
        }
    }
}

/// Grow to fit the image, stay inside the work area, and come to the front.
fn show_window() {
    let (main, size) = app(|a| (a.main, a.view.as_ref().map(|i| (i.w, i.ht))));
    unsafe {
        if IsIconic(main) != 0 {
            ShowWindow(main, SW_RESTORE);
        }
        // Once the user has sized the window, leave it as they like it.
        let chosen = app(|a| a.settings.window[2] > 0);
        if let (Some((w, h)), 0, false) = (size, IsZoomed(main), chosen) {
            let mut work: RECT = zeroed();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0);
            let win_w = (w + px(120)).clamp(px(MIN_WIDTH), (work.right - work.left).max(px(MIN_WIDTH)));
            let win_h = (h + px(140)).clamp(px(MIN_HEIGHT), (work.bottom - work.top).max(px(MIN_HEIGHT)));
            let mut at: RECT = zeroed();
            GetWindowRect(main, &mut at);
            let x = at.left.min(work.right - win_w).max(work.left);
            let y = at.top.min(work.bottom - win_h).max(work.top);
            SetWindowPos(main, null_mut(), x, y, win_w, win_h, SWP_NOZORDER);
        }
        ShowWindow(main, SW_SHOW);
        SetForegroundWindow(main);
    }
    if app(|a| a.library()) {
        video::refresh(); // files may have changed while the window was hidden
    }
    repaint();
}

/// Frame a new snip, if the setting is on.
fn outlined(img: Bitmap) -> Bitmap {
    let s = app(|a| a.settings);
    if s.outline {
        img.draw(|dc| unsafe {
            let brush = CreateSolidBrush(ui::bgr(COLORS[s.outline_color].1));
            for i in 0..2 {
                let r = RECT { left: i, top: i, right: img.w - i, bottom: img.ht - i };
                FrameRect(dc, &r, brush);
            }
            DeleteObject(brush);
        });
    }
    img
}

/// The overlay closed, with the new snip if there is one.
pub fn finish(result: Option<Bitmap>) {
    let (main, settings, quiet) = app(|a| {
        a.busy = false;
        (a.main, a.settings, a.from_shortcut && a.settings.notify)
    });
    let Some(img) = result else {
        // Cancelled: stay in the tray if that is where it started.
        if app(|a| a.was_visible) {
            show_window();
        }
        return;
    };
    video::close_trim();
    app(|a| {
        a.settings.video = false;
        a.video.gallery = false;
    });
    layout();
    load_image(outlined(img));
    app(|a| a.dirty = true);
    set_title("ScreenRust");
    if !quiet {
        show_window(); // on screen first; copying and saving follow
        unsafe { UpdateWindow(main) };
    }
    sync();
    if quiet {
        let done = match (settings.copy, settings.save) {
            (true, true) => "Snip copied and saved. Click to edit.",
            (true, false) => "Snip copied to the clipboard. Click to edit.",
            (false, true) => "Snip saved to Pictures\\ScreenRust. Click to edit.",
            _ => "Snip taken. Click to edit.",
        };
        tray::notify(main, done);
    }
}

fn page(a: &App) -> Page {
    if !a.settings.video && a.video.gallery {
        return Page::Gallery;
    }
    match (a.settings.video, a.video.trim.is_some()) {
        (false, _) => Page::Shots,
        (true, false) => Page::Video,
        (true, true) => Page::Trim,
    }
}

pub fn layout() {
    let main = window();
    let mut client: RECT = unsafe { zeroed() };
    unsafe { GetClientRect(main, &mut client) };
    if client.right <= 0 || client.bottom <= 0 {
        return; // minimised
    }
    let shown = app(|a| {
        a.layout = if a.fullscreen { layout::Layout::default() } else { layout::compute(client, a.scale, page(a)) };
        a.layout.buttons.clone()
    });
    unsafe {
        let keep = SWP_NOZORDER | SWP_NOACTIVATE;
        let mut moves = BeginDeferWindowPos(40);
        for id in all_buttons() {
            let button = GetDlgItem(main, id);
            moves = match shown.iter().find(|s| s.0 == id) {
                Some((_, r)) => DeferWindowPos(
                    moves, button, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, keep | SWP_SHOWWINDOW,
                ),
                None => DeferWindowPos(moves, button, null_mut(), 0, 0, 0, 0, keep | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE),
            };
        }
        EndDeferWindowPos(moves);
    }
}

/// Apply the "Interface size" choice on top of the Windows scale.
fn rescale() {
    app(|a| {
        a.scale = a.dpi * a.settings.interface as i32 / 100;
        ui::set_scale(a.scale);
    });
    layout();
    video::place_player();
    redraw_all();
}

/// Remember where the window is, so it reopens there.
fn remember_window() {
    if app(|a| a.fullscreen) {
        return; // the fullscreen rectangle is not where it should reopen
    }
    let main = window();
    let mut place: WINDOWPLACEMENT = unsafe { zeroed() };
    place.length = size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(main, &mut place) } == 0 {
        return;
    }
    let r = place.rcNormalPosition;
    store(|s| {
        s.window = [r.left, r.top, r.right - r.left, r.bottom - r.top];
        s.maximized = place.showCmd == SW_SHOWMAXIMIZED as u32
            || (place.showCmd == SW_SHOWMINIMIZED as u32 && place.flags & WPF_RESTORETOMAXIMIZED != 0);
    });
}

/// Cover the screen with no frame, or go back to where the window was.
fn toggle_fullscreen() {
    let main = window();
    let on = app(|a| {
        a.fullscreen = !a.fullscreen;
        a.fullscreen
    });
    unsafe {
        if on {
            let mut place: WINDOWPLACEMENT = zeroed();
            place.length = size_of::<WINDOWPLACEMENT>() as u32;
            GetWindowPlacement(main, &mut place);
            let style = GetWindowLongW(main, GWL_STYLE) as u32;
            app(|a| {
                a.saved_place = Some(place);
                a.saved_style = style;
            });
            let frame = WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
            SetWindowLongW(main, GWL_STYLE, (style & !frame) as i32);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut info);
            let r = info.rcMonitor;
            SetWindowPos(main, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOZORDER);
        } else {
            let (style, place) = app(|a| (a.saved_style, a.saved_place.take()));
            SetWindowLongW(main, GWL_STYLE, style as i32);
            if let Some(place) = place {
                SetWindowPlacement(main, &place);
            }
            SetWindowPos(main, null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
        }
    }
    layout();
    video::place_player();
    redraw_all();
}

fn label(id: i32) -> String {
    match id {
        REC => return video::record_label(),
        TARGET => return video::target_label(),
        PLAY_PAUSE => return video::play_label(),
        _ => {}
    }
    app(|a| match id {
        TAB_SHOTS => "Screenshot".into(),
        TAB_VIDEO => "Video".into(),
        REPLAY => "Replay".into(),
        LENGTH => match video::CLIP_LENGTHS[a.settings.length] {
            s if s < 60 => format!("Clip {s} s"),
            s => format!("Clip {} min", s / 60),
        },
        RESOLUTION => match record::RESOLUTIONS.get(a.settings.resolution) {
            Some(h) => format!("{h}p"),
            None => "Screen".into(),
        },
        RATE => match record::RATES.get(a.settings.rate) {
            Some(f) => format!("{f} fps"),
            None => "Screen Hz".into(),
        },
        SOUND => "Sound".into(),
        MIC => "Mic".into(),
        TRIM_SOUND => match a.video.trim.as_ref().is_some_and(|t| t.sound) {
            true => "Sound".into(),
            false => "No sound".into(),
        },
        MUTE_CLIP => "Mute".into(),
        PLAY => if a.video.gallery { "Edit".into() } else { "Watch".into() },
        RENAME => "Rename".into(),
        MERGE => "Merge".into(),
        GALLERY => "Gallery".into(),
        FILTER => a.video.filter.as_ref().map_or("All games".into(), |f| f.chars().take(12).collect()),
        SEARCH => match a.video.search.is_empty() {
            true => "Search".into(),
            false => format!("Find: {}", a.video.search.chars().take(8).collect::<String>()),
        },
        SORT => video::SORTS_SHORT[a.video.sort.min(4)].into(),
        COPY_FILE => "Copy file".into(),
        TRIM => "Trim".into(),
        COMPRESS => "Compress".into(),
        STAR => match a.video.selected.iter().all(|&i| a.video.clips.get(i).is_some_and(|c| c.starred)) {
            true if !a.video.selected.is_empty() => "Unstar".into(),
            _ => "Star".into(),
        },
        UPLOAD => "Upload".into(),
        DELETE => "Delete".into(),
        VIDEO_FOLDER => "Open folder".into(),
        TRIM_CANCEL => "Back".into(),
        GIF => "GIF".into(),
        CAPTION => "Caption".into(),
        VOLUME => format!("{}%", a.volume),
        SPEED => format!("{}x", a.speed),
        STEP => "Step".into(),
        TRIM_SAVE => "Save trimmed".into(),
        TRIM_CUT => "Cut out".into(),
        TRIM_UNDO => "Undo cut".into(),
        NEW => "New snip".into(),
        MODE => MODES[a.settings.mode].into(),
        DELAY => match a.settings.delay {
            0 => "No delay".into(),
            1 => "1 second".into(),
            n => format!("{n} seconds"),
        },
        AUTOCOPY => "Auto-copy".into(),
        AUTOSAVE => "Auto-save".into(),
        OPEN => "Open".into(),
        SAVE => "Save as".into(),
        COPY => "Copy".into(),
        SHARE => "Share".into(),
        MORE => "More".into(),
        PEN => "Pen".into(),
        PENCIL => "Pencil".into(),
        HIGHLIGHT => "Marker".into(),
        ERASER => "Eraser".into(),
        SHAPES => "Shapes".into(),
        COLOR => COLORS[a.colors[a.slot()]].0.into(),
        SIZE => format!("{} px", SIZES[a.sizes[a.slot()]]),
        GUIDES => match a.guide {
            None => "Guides".into(),
            Some(Guide::Ruler { .. }) => "Ruler".into(),
            Some(Guide::Protractor { .. }) => "Protractor".into(),
        },
        CROP => "Crop".into(),
        UNDO => "Undo".into(),
        REDO => "Redo".into(),
        ZOOM_OUT => "-".into(),
        ZOOM_IN => "+".into(),
        ZOOM => a.zoom.map_or("Fit".into(), |z| format!("{:.0}%", z * 100.0)),
        _ => String::new(),
    })
}

pub fn redraw_button(id: i32) {
    let main = window();
    let text = label(id);
    unsafe {
        let button = GetDlgItem(main, id);
        let mut old = [0u16; 64];
        let len = GetWindowTextW(button, old.as_mut_ptr(), old.len() as i32).max(0) as usize;
        if String::from_utf16_lossy(&old[..len]) != text {
            SetWindowTextW(button, wide(&text).as_ptr());
        }
        InvalidateRect(button, null(), 0);
    }
}

/// A clip was picked: only the buttons that act on it can look different.
pub fn selection_changed() {
    update_enabled();
    [PLAY, COPY_FILE, STAR, RENAME, MERGE, MUTE_CLIP, COMPRESS, UPLOAD, DELETE].into_iter().for_each(redraw_button);
}

pub fn redraw_all() {
    update_enabled();
    all_buttons().for_each(redraw_button);
    repaint();
}

pub fn set_mode(mode: usize) {
    app(|a| {
        a.settings.mode = mode;
        a.settings.store();
    });
    redraw_button(MODE);
}

/// Grey out what cannot do anything yet.
fn update_enabled() {
    let (main, has, undo, redo) = app(|a| {
        let d = a.doc.as_ref();
        (a.main, d.is_some(), d.is_some_and(Doc::can_undo), d.is_some_and(Doc::can_redo))
    });
    let image = [
        COPY, SAVE, SHARE, PEN, PENCIL, HIGHLIGHT, ERASER, SHAPES, COLOR, SIZE, GUIDES, CROP, ZOOM_OUT, ZOOM, ZOOM_IN,
    ];
    let states = image.map(|id| (id, has)).into_iter().chain([(UNDO, undo), (REDO, redo)]);
    let count = video::selection_count();
    // Watching and renaming take exactly one file; merging two or more; uploading any number.
    let gallery = app(|a| a.video.gallery);
    let video = [PLAY, RENAME]
        .map(|id| (id, count == 1))
        .into_iter()
        .chain([(MERGE, count > 1 && !gallery)])
        .chain([COPY_FILE, STAR, MUTE_CLIP, COMPRESS, DELETE, UPLOAD].map(|id| (id, count > 0)));
    for (id, on) in states.chain(video) {
        unsafe { EnableWindow(GetDlgItem(main, id), BOOL::from(on)) };
    }
}

fn kind(a: &App, id: i32) -> ui::Kind {
    let slot = a.slot();
    let on = a.tool == id;
    let rail = |icon| ui::Kind::Rail(icon, on);
    match id {
        NEW | TRIM_SAVE => ui::Kind::Primary,
        REC => ui::Kind::Record(a.video.recording.is_some()),
        TAB_SHOTS => ui::Kind::Tab(!a.settings.video && !a.video.gallery),
        GALLERY => ui::Kind::Tab(a.video.gallery && !a.settings.video),
        TAB_VIDEO => ui::Kind::Tab(a.settings.video),
        REPLAY => ui::Kind::Check(a.settings.replay),
        SOUND => ui::Kind::Check(a.settings.sound),
        MIC => ui::Kind::Check(a.settings.mic),
        TRIM_SOUND => ui::Kind::Check(a.video.trim.as_ref().is_some_and(|t| t.sound)),
        TARGET | FILTER | LENGTH | RESOLUTION | RATE => ui::Kind::Chooser,
        AUTOCOPY => ui::Kind::Check(a.settings.copy),
        AUTOSAVE => ui::Kind::Check(a.settings.save),
        MODE | DELAY | SORT => ui::Kind::Chooser,
        PLAY => ui::Kind::Action(if a.video.gallery { ui::glyph::EDIT } else { ui::glyph::PLAY }),
        STAR => ui::Kind::Action(ui::glyph::STAR),
        RENAME => ui::Kind::Action(ui::glyph::RENAME),
        COPY_FILE => ui::Kind::Action(ui::glyph::COPY),
        UPLOAD => ui::Kind::Action(ui::glyph::UPLOAD),
        MUTE_CLIP => ui::Kind::Action(ui::glyph::MUTE),
        COMPRESS => ui::Kind::Action(ui::glyph::COMPRESS),
        MERGE => ui::Kind::Action(ui::glyph::MERGE),
        DELETE => ui::Kind::Action(ui::glyph::DELETE),
        VIDEO_FOLDER => ui::Kind::Action(ui::glyph::FOLDER),
        PEN => rail(ui::Icon::Glyph(ui::glyph::PEN)),
        PENCIL => rail(ui::Icon::Glyph(ui::glyph::PENCIL)),
        HIGHLIGHT => rail(ui::Icon::Glyph(ui::glyph::MARKER)),
        ERASER => rail(ui::Icon::Glyph(ui::glyph::ERASER)),
        SHAPES => rail(ui::Icon::Shapes),
        CROP => rail(ui::Icon::Glyph(ui::glyph::CROP)),
        COLOR => ui::Kind::Rail(ui::Icon::Color(COLORS[a.colors[slot]].1), false),
        SIZE => ui::Kind::Rail(ui::Icon::Size(SIZES[a.sizes[slot]]), false),
        GUIDES => ui::Kind::Rail(ui::Icon::Glyph(ui::glyph::RULER), a.guide.is_some()),
        _ => ui::Kind::Plain,
    }
}

fn draw_button(d: &DRAWITEMSTRUCT) {
    let id = d.CtlID as i32;
    let (kind, dpi) = app(|a| (kind(a, id), a.scale));
    ui::draw_item(d, kind, &label(id), dpi);
}

enum Entry {
    Item(i32, String, bool), // command, text, checked
    Line,
    Sub(String, Vec<Entry>), // a submenu, which may hold anything
}

fn item(id: i32, text: impl Into<String>, checked: bool) -> Entry {
    Entry::Item(id, text.into(), checked)
}

fn sub(title: impl Into<String>, entries: Vec<Entry>) -> Entry {
    Entry::Sub(title.into(), entries)
}

/// Plain choices as entries: (command, text, checked).
fn choices(items: Vec<(i32, String, bool)>) -> Vec<Entry> {
    items.into_iter().map(|(id, text, checked)| item(id, text, checked)).collect()
}

/// Add entries to a menu, submenus included.
unsafe fn add_entries(menu: HMENU, entries: &[Entry]) {
    unsafe {
        let flags = |checked: bool| if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
        for e in entries {
            match e {
                Entry::Item(id, text, checked) => {
                    AppendMenuW(menu, flags(*checked), *id as usize, wide(text).as_ptr());
                }
                Entry::Line => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                Entry::Sub(title, inner) => {
                    let sub = CreatePopupMenu();
                    add_entries(sub, inner);
                    // The parent menu owns and destroys the submenu.
                    AppendMenuW(menu, MF_POPUP, sub as usize, wide(title).as_ptr());
                }
            }
        }
    }
}

/// Show a popup menu under `button` (or at the pointer) and return the chosen command.
fn menu(button: Option<i32>, entries: &[Entry]) -> i32 {
    let main = window();
    unsafe {
        let mut at = POINT { x: 0, y: 0 };
        match button.filter(|&id| IsWindowVisible(GetDlgItem(main, id)) != 0) {
            Some(id) => {
                let mut r: RECT = zeroed();
                GetWindowRect(GetDlgItem(main, id), &mut r);
                at = POINT { x: r.left, y: r.bottom };
            }
            None => {
                GetCursorPos(&mut at);
            }
        }
        let menu = CreatePopupMenu();
        add_entries(menu, entries);
        SetForegroundWindow(main); // lets a tray menu close on an outside click
        let pick = TrackPopupMenu(menu, TPM_RETURNCMD, at.x, at.y, 0, main, null());
        DestroyMenu(menu);
        pick
    }
}

/// A menu of numbered choices; returns the picked index.
fn choose(button: i32, items: &[String], current: usize) -> Option<usize> {
    let entries: Vec<Entry> =
        items.iter().enumerate().map(|(i, s)| item(i as i32 + 1, s, i == current)).collect();
    let pick = menu(Some(button), &entries);
    (pick > 0).then(|| pick as usize - 1)
}

/// Switch between the editor, the videos and the screenshot gallery.
fn show_library(video: bool, gallery: bool) {
    video::close_trim();
    store(|s| s.video = video);
    app(|a| {
        a.video.gallery = gallery;
        a.video.selected.clear();
        a.video.filter = None;
        a.video.clips.clear();
    });
    if video || gallery {
        video::refresh();
    }
    layout();
    redraw_all();
}

/// A screenshot picked in the gallery goes back into the editor.
pub fn edit_screenshot(path: &Path) {
    show_library(false, false);
    open_path(path);
}

fn chosen_monitor() -> Option<gpu::Monitor> {
    let index = app(|a| a.settings.monitor) as usize;
    let mut all = gpu::monitors();
    (index < all.len()).then(|| all.swap_remove(index)).or_else(|| all.into_iter().next())
}

fn more_menu() {
    let s = app(|a| a.settings);
    let has = app(|a| a.doc.is_some());
    let shortcut = format!("Change screenshot key ({})...", hotkey::name(s.key));
    let clip_shortcut = format!("Change save-clip key ({})...", hotkey::name(s.clip_key));
    let record_shortcut = format!("Change record key ({})...", hotkey::name(s.record_key));
    let colors = COLORS
        .iter()
        .enumerate()
        .map(|(i, c)| (OUTLINE_COLOR + i as i32, c.0.to_string(), i == s.outline_color))
        .collect();
    let limits = LIMITS
        .iter()
        .enumerate()
        .map(|(i, gb)| (LIMIT + i as i32, format!("{gb} GB"), *gb == s.limit_gb))
        .collect();
    let screens = gpu::monitors();
    let volumes = |base: i32, now: u32| {
        VOLUMES.iter().enumerate().map(|(i, v)| (base + i as i32, format!("{v}%"), *v == now)).collect::<Vec<_>>()
    };
    let talk_shortcut = format!("Change push-to-talk key ({})...", hotkey::name(s.talk_key));
    let mute_shortcut = format!("Change mute-mic key ({})...", hotkey::name(s.mute_key));
    let sizes = INTERFACE_SIZES
        .iter()
        .enumerate()
        .map(|(i, v)| (INTERFACE + i as i32, format!("{v}%"), *v == s.interface))
        .collect();
    // Buttons that did not fit the window come first.
    let moved: Vec<(i32, String, bool)> = app(|a| a.layout.hidden.clone())
        .into_iter()
        .map(|id| {
            let text = match id {
                ZOOM_IN => "Zoom in".to_string(),
                ZOOM_OUT => "Zoom out".to_string(),
                ZOOM => "Zoom: fit or actual size".to_string(),
                _ => label(id),
            };
            let on = app(|a| match id {
                AUTOCOPY => a.settings.copy,
                AUTOSAVE => a.settings.save,
                SOUND => a.settings.sound,
                MIC => a.settings.mic,
                _ => false,
            });
            (id, text, on)
        })
        .collect();
    let mut entries = Vec::new();
    for (id, text, on) in &moved {
        entries.push(item(*id, text, *on));
    }
    if !moved.is_empty() {
        entries.push(Entry::Line);
    }
    if has && !s.video {
        entries.extend([
            item(PRINT, "Print...\tCtrl+P", false),
            item(OPEN_WITH, "Open with...", false),
            item(CLEAR, "Erase all ink and shapes", false),
            Entry::Line,
        ]);
    }
    let badges = vec![
        (BADGE, "Off".to_string(), s.badge == 0),
        (BADGE + 2, "Dim".to_string(), s.badge == 2),
        (BADGE + 1, "Full".to_string(), s.badge == 1),
    ];
    let mut files = vec![
        item(FOLDER, "Open screenshots folder", false),
        item(SHOTS_DIR, "Change screenshots folder...", false),
        item(VIDEOS_DIR, "Change videos folder...", false),
        item(BACKUP_DIR, "Back up starred clips to...", false),
    ];
    if library::folder(library::Folder::Backup).is_some() {
        files.push(item(BACKUP_OFF, "Stop backing up", false));
    }
    let screens_list: Vec<(i32, String, bool)> = screens
        .iter()
        .enumerate()
        .map(|(i, m)| (MONITOR + i as i32, format!("Screen {}: {}x{}", i + 1, m.width, m.height), i as u32 == s.monitor))
        .collect();
    let mut recording = vec![
        sub("Video codec", choices(video::CODECS.iter().enumerate().map(|(i, c)| (
            CODEC + i as i32,
            if video::codec_available(i) { c.to_string() } else { format!("{c} - not supported here") },
            i == s.codec,
        )).collect())),
        sub("Clip quality", choices(video::QUALITY_NAMES.iter().enumerate().map(|(i, q)| (QUALITY + i as i32, q.to_string(), i == s.quality)).collect())),
        item(COUNTDOWN, "Count down before recording", s.countdown),
        item(SEPARATE_MIC, "Keep the microphone as a separate track", s.separate_mic),
        item(EXACT, "Exact clip length (off keeps up to a second more)", s.exact),
        item(FAVOR, "Prioritize recording over the game", s.favor_recording),
        item(AUTOSTART, "Turn Replay on when a game is fullscreen", s.autostart),
        item(APP_SOUND, "Only the recorded window's sound", s.app_sound),
        item(CLIP_SOUND, "Play a sound when a clip is saved", s.clip_sound),
        item(TALK, "Mic is push-to-talk", s.talk),
        sub("Computer sound volume", choices(volumes(GAME_VOLUME, s.game_volume))),
        sub("Mic volume", choices(volumes(MIC_VOLUME, s.mic_volume))),
        sub("The last-clip timer", choices(badges)),
        if gpu::windows_11() {
            item(BORDER, "Show the border around the recorded window", s.capture_border)
        } else {
            item(BORDER, "Hide the window border by trimming the window out of the screen", s.cut_window)
        },
    ];
    if screens.len() > 1 {
        recording.push(sub("Record which screen", choices(screens_list)));
    }
    entries.extend([
        sub("Files and folders", files),
        sub("Shortcuts", vec![
            item(SHORTCUT, &shortcut, false),
            item(CLIP_SHORTCUT, &clip_shortcut, false),
            item(RECORD_SHORTCUT, &record_shortcut, false),
            item(TALK_SHORTCUT, &talk_shortcut, false),
            item(MUTE_SHORTCUT, &mute_shortcut, false),
        ]),
        sub("Snips", vec![
            item(ASK, "Ask to save unsaved snips", s.ask),
            item(OUTLINE, "Outline new snips", s.outline),
            sub("Outline color", choices(colors)),
        ]),
        sub("Recording", recording),
        sub("Storage", vec![
            sub("Video storage limit", choices(limits)),
            item(AUTOCLEAN, "Auto-clean: recycle oldest unstarred over the limit", s.autoclean),
        ]),
        sub("Window and startup", vec![
            item(TRAY, "Keep running in the tray when closed", s.tray),
            item(NOTIFY, "Notify after a shortcut snip instead of opening", s.notify),
            item(STARTUP, "Start with Windows", settings::starts_with_windows()),
            sub("Interface size", choices(sizes)),
            item(FULLSCREEN, "Fullscreen (F11)", false),
        ]),
        sub("Uploads and updates", vec![
            item(UPLOAD_SETUP, if library::discord_webhook().is_some() { "Change Discord webhook..." } else { "Set Discord webhook..." }, false),
            item(AUTO_SEND, "Send new clips to Discord automatically", s.auto_send),
            sub("Webhook size limit (server boosts)", choices(video::WEBHOOK_LIMITS.iter().enumerate()
                .map(|(i, l)| (WEBHOOK_LIMIT + i as i32, l.1.to_string(), i == s.webhook_limit)).collect())),
            item(BATCH_CLIP, "Keep all clip links on the clipboard", s.batch_clip),
            Entry::Line,
            item(COPY_LINKS, format!("Copy clip links ({})", library::batch_links().len()), false),
            item(COPY_BATCH, "Copy batch as files (for Nitro)", false),
            item(NEW_BATCH, "Start a new batch...", false),
            Entry::Line,
            item(CHECK_UPDATE, "Check for updates now", false),
            item(AUTO_UPDATE, "Check for updates automatically", s.auto_update),
        ]),
        Entry::Line,
        item(EXIT, "Exit", false),
    ]);
    let pick = menu(Some(MORE), &entries);
    if pick > 0 {
        command(pick);
    }
}

fn store(f: impl FnOnce(&mut Settings)) {
    app(|a| {
        f(&mut a.settings);
        a.settings.store();
    });
}

/// What a webhook's size limit costs the user.
fn compression_warning(limit: usize) -> String {
    format!(
        "Clips above {} MB are compressed before they are sent. This has a cost:\n\
        - The sent copy looks worse, mostly in fast motion. Longer clips lose more.\n\
        - Compression uses your graphics card or processor, so your game can lose frames for a moment.\n\
        - The clip arrives later.\n\n\
        Your original clip does not change. To avoid compression, use shorter clips or a lower resolution. \
        With Nitro, use \"Copy batch as files\" and paste the originals yourself.",
        video::WEBHOOK_LIMITS[limit].0
    )
}

/// Turn automatic sending on, after the user has seen where clips go and what it costs.
fn start_auto_send() {
    if library::discord_webhook().is_none() {
        message(
            "Automatic sending needs a Discord webhook.\n\n\
            In Discord, open Server Settings > Integrations > Webhooks. Make a webhook, choose its channel, and copy its URL. \
            Paste the URL in the next window.\n\n\
            Keep the URL secret. Anyone who has it can post to your channel.",
            MB_ICONINFORMATION,
        );
        command(UPLOAD_SETUP);
        if library::discord_webhook().is_none() {
            message("Automatic sending stays off, because no webhook is set. The URL must start with https://", MB_ICONINFORMATION);
            return;
        }
    }
    message(
        "Next, choose the boost level of the server your webhook posts to. It sets the largest file the webhook can send.\n\n\
        Your own Nitro does not count here, because a webhook does not post as you. If you are not sure, choose 20 MB.",
        MB_ICONINFORMATION,
    );
    let (current, clipboard) = app(|a| (a.settings.webhook_limit, a.settings.batch_clip));
    let items: Vec<String> = video::WEBHOOK_LIMITS.iter().map(|l| l.1.to_string()).collect();
    let Some(limit) = choose(MORE, &items, current) else { return };
    message(&compression_warning(limit), MB_ICONINFORMATION);
    let question = format!(
        "Send every new clip to Discord?\n\n\
        Each clip goes out as soon as it is saved, before you can trim it. Everyone who can see the channel can watch it. \
        Uploads use your internet connection while you play. Recordings are not sent.{}",
        if clipboard {
            "\n\nEach upload also puts all clip links on your clipboard and replaces what you copied. \
            You can turn that off under More > Uploads and updates."
        } else {
            ""
        }
    );
    if message(&question, MB_YESNO | MB_ICONWARNING) == IDYES {
        video::forget_refusal();
        store(|s| {
            s.webhook_limit = limit;
            s.auto_send = true;
        });
    }
}

fn set_tool(tool: i32) {
    app(|a| {
        a.tool = tool;
        a.selected = None;
        a.cropping = None;
    });
    redraw_all();
}

pub fn zoom_by(steps: i32) {
    let main = window();
    let mut client: RECT = unsafe { zeroed() };
    unsafe { GetClientRect(main, &mut client) };
    app(|a| {
        let Some((_, k)) = canvas::placement(a, client) else { return };
        a.zoom = Some((k * 1.25f64.powi(steps)).clamp(0.1, 8.0));
    });
    redraw_button(ZOOM);
    repaint();
}

fn step_history(forward: bool) {
    let moved = app(|a| {
        a.selected = None;
        a.cropping = None;
        a.doc.as_mut().is_some_and(|d| if forward { d.redo() } else { d.undo() })
    });
    if moved {
        changed();
        sync();
    }
}

fn delete_selected() {
    let gone = app(|a| {
        let (Some(d), Some(i)) = (a.doc.as_mut(), a.selected.take()) else { return false };
        if i >= d.items.len() {
            return false;
        }
        d.checkpoint();
        d.items.remove(i);
        true
    });
    if gone {
        changed();
        sync();
    }
}

fn apply_crop() {
    let cropped = app(|a| {
        let (Some(d), Some(r)) = (a.doc.as_mut(), a.cropping.take()) else { return false };
        d.checkpoint();
        d.crop = r;
        a.zoom = None;
        a.pan = (0, 0);
        true
    });
    if cropped {
        changed();
        set_tool(PEN);
        sync();
    }
}

/// Stop listening for a new shortcut and keep the old one.
fn cancel_recording() {
    if hotkey::recording() {
        hotkey::record(false);
        repaint();
    }
}

fn command(id: i32) {
    let main = window();
    cancel_recording();
    match id {
        NEW => new_snip(false),
        TAB_SHOTS => show_library(false, false),
        TAB_VIDEO => show_library(true, false),
        REC | TOGGLE_RECORD => video::toggle_recording(),
        SAVE_CLIP => video::save_clip(),
        REPLAY => {
            store(|s| s.replay = !s.replay);
            video::apply();
            redraw_all();
        }
        SOUND | MIC => {
            store(|s| if id == SOUND { s.sound = !s.sound } else { s.mic = !s.mic });
            video::apply();
            redraw_button(id);
        }
        LENGTH => {
            let items: Vec<String> = video::CLIP_LENGTHS
                .iter()
                .map(|&s| if s < 60 { format!("Save the last {s} seconds") } else { format!("Save the last {} min", s / 60) })
                .collect();
            if let Some(i) = choose(LENGTH, &items, app(|a| a.settings.length)) {
                store(|s| s.length = i);
                video::apply();
                redraw_all();
            }
        }
        RESOLUTION => {
            let screen = chosen_monitor();
            // Never offer more than the screen has; say which sizes could not be tested.
            let fits: Vec<usize> = (0..record::RESOLUTIONS.len())
                .filter(|&i| screen.as_ref().is_none_or(|m| record::RESOLUTIONS[i] <= m.height))
                .collect();
            let mut items: Vec<String> = fits
                .iter()
                .map(|&i| match record::RESOLUTIONS[i] {
                    h if h > 1080 => format!("{h}p (untested)"),
                    h => format!("{h}p"),
                })
                .collect();
            items.push(match &screen {
                Some(m) => format!("Screen (native) {}p", m.height),
                None => "Screen (native)".into(),
            });
            let stored = app(|a| a.settings.resolution);
            let current = if stored >= record::RESOLUTIONS.len() {
                items.len() - 1
            } else {
                fits.iter().position(|&i| i == stored).unwrap_or(fits.len().saturating_sub(1))
            };
            if let Some(i) = choose(RESOLUTION, &items, current) {
                store(|s| s.resolution = fits.get(i).copied().unwrap_or(record::RESOLUTIONS.len()));
                video::remember_profile();
                video::apply();
                redraw_button(RESOLUTION);
            }
        }
        RATE => {
            let screen = chosen_monitor();
            let hz = screen.as_ref().map_or(240, |m| m.hz.max(60) + 1);
            let fits: Vec<usize> = (0..record::RATES.len()).filter(|&i| record::RATES[i] <= hz).collect();
            let mut items: Vec<String> = fits
                .iter()
                .map(|&i| match record::RATES[i] {
                    f if f > 60 => format!("{f} fps (untested)"),
                    f => format!("{f} fps"),
                })
                .collect();
            items.push(format!("Screen refresh ({} fps)", screen.as_ref().map_or(60, |m| m.hz.max(15))));
            let stored = app(|a| a.settings.rate);
            let current = if stored >= record::RATES.len() {
                items.len() - 1
            } else {
                fits.iter().position(|&i| i == stored).unwrap_or(fits.len().saturating_sub(1))
            };
            if let Some(i) = choose(RATE, &items, current) {
                store(|s| s.rate = fits.get(i).copied().unwrap_or(record::RATES.len()));
                video::remember_profile();
                video::apply();
                redraw_button(RATE);
            }
        }
        PLAY => video::open_selected(),
        GALLERY => {
            let open = !app(|a| a.video.gallery);
            show_library(false, open);
        }
        PLAY_PAUSE => video::play_pause(),
        RENAME => video::rename(),
        MERGE => video::merge(),
        FULLSCREEN => toggle_fullscreen(),
        TARGET => {
            let windows = video::open_windows();
            let (follow, picked) = app(|a| (a.settings.follow_game, a.video.window));
            let mut items = vec!["Whole screen".to_string(), "Current game (auto-find)".to_string()];
            items.extend(windows.iter().map(|w| format!("Window: {}", w.1.chars().take(50).collect::<String>())));
            let current = if follow { 1 } else { windows.iter().position(|w| w.0 == picked).map_or(0, |i| i + 2) };
            if let Some(i) = choose(TARGET, &items, current) {
                video::pick_target(if i >= 2 { windows[i - 2].0 } else { 0 }, i == 1);
            }
        }
        FILTER => {
            let games = app(|a| a.video.games.clone());
            let mut items = vec!["All games".to_string()];
            items.extend(games.iter().cloned());
            let now = app(|a| a.video.filter.clone());
            let current = games.iter().position(|g| Some(g) == now.as_ref()).map_or(0, |i| i + 1);
            if let Some(i) = choose(FILTER, &items, current) {
                app(|a| {
                    a.video.filter = i.checked_sub(1).and_then(|i| games.get(i).cloned());
                    a.video.selected.clear();
                });
                video::refresh();
                redraw_all();
            }
        }
        COPY_FILE => video::copy_file(),
        SEARCH => {
            let now = app(|a| a.video.search.clone());
            if let Some(text) =
                input::ask_text("Search", "Show only files whose name contains this text. Leave it empty for all.", &now)
            {
                app(|a| a.video.search = text.trim().to_string());
                video::refresh();
                redraw_all();
            }
        }
        SORT => {
            let items: Vec<String> = video::SORTS.iter().map(|s| s.to_string()).collect();
            if let Some(i) = choose(SORT, &items, app(|a| a.video.sort)) {
                app(|a| a.video.sort = i);
                video::refresh();
                redraw_all();
            }
        }
        STAR => video::star(),
        COMPRESS => {
            let mut entries = vec![
                item(1, "Fit Discord's 20 MB", false),
                item(2, "Nearly the same, smaller file", false),
                item(3, "Small (720p)", false),
            ];
            if media::has_hevc_encoder() {
                entries.push(item(4, "Smallest: HEVC (may not play on phones)", false));
            }
            let pick = menu(Some(COMPRESS), &entries);
            if pick > 0 {
                video::compress(pick as usize - 1);
            }
        }
        DELETE => video::delete(),
        VIDEO_FOLDER => video::open_folder(),
        TRIM_CANCEL => video::close_trim(),
        TRIM_SAVE => video::save_trim(),
        TRIM_CUT => video::cut_out(),
        TRIM_UNDO => video::undo_cut(),
        TRIM_SOUND => video::toggle_trim_sound(),
        MUTE_CLIP => video::mute_clip(),
        GIF => video::export_gif(),
        CAPTION => video::caption_menu(),
        VOLUME => video::cycle_volume(),
        SPEED => video::cycle_speed(),
        STEP => video::step_frame(),
        UPLOAD => {
            let discord = if library::discord_webhook().is_some() {
                "Discord: send to your server"
            } else {
                "Discord: set a webhook under More first"
            };
            let entries = [
                item(1, "Catbox: link stays up, 200 MB max", false),
                item(2, "Litterbox: link lasts 3 days, 1 GB max", false),
                item(5, "Pixeldrain: link stays while the file is watched", false),
                item(6, discord, false),
                Entry::Line,
                item(3, "Open Streamable in the browser", false),
                item(4, "Open YouTube upload in the browser", false),
            ];
            match menu(Some(UPLOAD), &entries) {
                n @ 1..=2 => video::upload(n as usize - 1),
                n @ 3..=4 => video::upload_site(n == 4),
                5 => video::upload(2),
                6 => video::upload(3),
                _ => {}
            }
        }
        MODE => {
            let items: Vec<String> = MODES.iter().map(|m| m.to_string()).collect();
            if let Some(i) = choose(MODE, &items, app(|a| a.settings.mode)) {
                set_mode(i);
            }
        }
        DELAY => {
            let items: Vec<String> = DELAYS
                .iter()
                .map(|&n| match n {
                    0 => "No delay".into(),
                    1 => "1 second".into(),
                    n => format!("{n} seconds"),
                })
                .collect();
            let current = DELAYS.iter().position(|&n| n == app(|a| a.settings.delay)).unwrap_or(0);
            if let Some(i) = choose(DELAY, &items, current) {
                store(|s| s.delay = DELAYS[i]);
                redraw_button(DELAY);
            }
        }
        AUTOCOPY => {
            store(|s| s.copy = !s.copy);
            redraw_button(AUTOCOPY);
        }
        AUTOSAVE => {
            store(|s| s.save = !s.save);
            redraw_button(AUTOSAVE);
        }
        OPEN => {
            if let Some((path, _)) = dialog_path(false) {
                open_path(&path);
            }
        }
        SAVE => {
            save_as();
        }
        COPY => copy_current(),
        SHARE => {
            if let Some(path) = temp_copy()
                && let Err(e) = share::share(main, &path)
            {
                message(&format!("Windows could not open the share window: {}", e.message()), MB_ICONERROR);
            }
        }
        MORE => more_menu(),
        PEN | PENCIL | HIGHLIGHT | ERASER | CROP => set_tool(id),
        SHAPES => {
            let (shape, fill) = app(|a| (a.shape, a.fill));
            let kinds = [ShapeKind::Line, ShapeKind::Arrow, ShapeKind::Rect, ShapeKind::Oval];
            let names = ["Line", "Arrow", "Rectangle", "Oval"];
            let mut entries: Vec<Entry> =
                (0..4).map(|i| item(i as i32 + 1, names[i], shape == kinds[i])).collect();
            let mut fills = vec![(100, "No fill".to_string(), fill.is_none())];
            fills.extend(COLORS.iter().enumerate().map(|(i, c)| (101 + i as i32, c.0.to_string(), fill == Some(i))));
            entries.push(Entry::Line);
            entries.push(sub("Fill", choices(fills)));
            match menu(Some(SHAPES), &entries) {
                n @ 1..=4 => {
                    app(|a| a.shape = kinds[n as usize - 1]);
                    set_tool(SHAPES);
                }
                n @ 100.. => {
                    app(|a| a.fill = (n > 100).then(|| n as usize - 101));
                    set_tool(SHAPES);
                }
                _ => {}
            }
        }
        COLOR => {
            let items: Vec<String> = COLORS.iter().map(|c| c.0.to_string()).collect();
            if let Some(i) = choose(COLOR, &items, app(|a| a.colors[a.slot()])) {
                app(|a| {
                    let slot = a.slot();
                    a.colors[slot] = i;
                });
                redraw_all();
            }
        }
        SIZE => {
            let items: Vec<String> = SIZES.iter().map(|s| format!("{s} px")).collect();
            if let Some(i) = choose(SIZE, &items, app(|a| a.sizes[a.slot()])) {
                app(|a| {
                    let slot = a.slot();
                    a.sizes[slot] = i;
                });
                redraw_button(SIZE);
            }
        }
        GUIDES => {
            let items = ["No guide", "Ruler", "Protractor"].map(String::from);
            let current = app(|a| match a.guide {
                None => 0,
                Some(Guide::Ruler { .. }) => 1,
                Some(Guide::Protractor { .. }) => 2,
            });
            if let Some(i) = choose(GUIDES, &items, current) {
                app(|a| {
                    let Some(d) = &a.doc else { return };
                    let (x, y) = (
                        (d.crop.left + d.crop.right) as f64 / 2.0,
                        (d.crop.top + d.crop.bottom) as f64 / 2.0,
                    );
                    let radius = ((d.crop.bottom - d.crop.top) as f64 / 3.0).clamp(60.0, 300.0);
                    a.guide = match i {
                        1 => Some(Guide::Ruler { x, y, degrees: 0.0 }),
                        2 => Some(Guide::Protractor { x, y, radius }),
                        _ => None,
                    };
                });
                redraw_all();
            }
        }
        UNDO => step_history(false),
        REDO => step_history(true),
        ZOOM_OUT => zoom_by(-1),
        ZOOM_IN => zoom_by(1),
        ZOOM => {
            // Toggle between fitting the window and actual size.
            app(|a| {
                a.zoom = if a.zoom.is_none() { Some(1.0) } else { None };
                a.pan = (0, 0);
            });
            redraw_button(ZOOM);
            repaint();
        }
        PRINT => {
            if let Some(path) = temp_copy() {
                shell("print", &path); // the Windows "Print Pictures" window
            }
        }
        OPEN_WITH => open_with(),
        CLEAR => {
            let cleared = app(|a| {
                let Some(d) = a.doc.as_mut().filter(|d| !d.items.is_empty()) else { return false };
                d.checkpoint();
                d.items.clear();
                a.selected = None;
                true
            });
            if cleared {
                changed();
                sync();
            }
        }
        FOLDER => {
            let dir = library::screenshots();
            match std::fs::create_dir_all(&dir) {
                Ok(()) => shell("open", &dir),
                Err(e) => {
                    message(&e.to_string(), MB_ICONERROR);
                }
            }
        }
        SHORTCUT | CLIP_SHORTCUT | RECORD_SHORTCUT | MUTE_SHORTCUT | TALK_SHORTCUT => {
            app(|a| a.rebinding = match id {
                CLIP_SHORTCUT => 1,
                RECORD_SHORTCUT => 2,
                MUTE_SHORTCUT => 3,
                TALK_SHORTCUT => 4, // not a hotkey: the recorder polls it
                _ => 0,
            });
            hotkey::record(true);
            unsafe { SetFocus(main) };
            repaint();
        }
        ASK => store(|s| s.ask = !s.ask),
        OUTLINE => store(|s| s.outline = !s.outline),
        AUTOCLEAN => store(|s| s.autoclean = !s.autoclean),
        FAVOR => {
            store(|s| s.favor_recording = !s.favor_recording);
            video::apply();
        }
        n if (BADGE..BADGE + 3).contains(&n) => {
            store(|s| s.badge = (n - BADGE) as usize);
            video::tick_badge();
        }
        BORDER => {
            if gpu::windows_11() {
                store(|s| s.capture_border = !s.capture_border);
            } else {
                store(|s| s.cut_window = !s.cut_window);
            }
            video::apply();
        }
        EXACT => {
            store(|s| s.exact = !s.exact);
            video::apply();
        }
        n if (INTERFACE..INTERFACE + INTERFACE_SIZES.len() as i32).contains(&n) => {
            store(|s| s.interface = INTERFACE_SIZES[(n - INTERFACE) as usize]);
            rescale();
        }
        CLIP_SOUND => store(|s| s.clip_sound = !s.clip_sound),
        APP_SOUND => {
            store(|s| s.app_sound = !s.app_sound);
            video::apply();
        }
        TALK => {
            store(|s| s.talk = !s.talk);
            video::apply_mic();
        }
        n if (GAME_VOLUME..GAME_VOLUME + 7).contains(&n) => {
            store(|s| s.game_volume = VOLUMES[(n - GAME_VOLUME) as usize]);
            video::apply_mic();
        }
        n if (MIC_VOLUME..MIC_VOLUME + 7).contains(&n) => {
            store(|s| s.mic_volume = VOLUMES[(n - MIC_VOLUME) as usize]);
            video::apply_mic();
        }
        AUTOSTART => {
            store(|s| s.autostart = !s.autostart);
            apply_tray();
            video::watch_for_game();
        }
        SHOTS_DIR | VIDEOS_DIR | BACKUP_DIR => {
            let (folder, title) = match id {
                SHOTS_DIR => (library::Folder::Screenshots, "Folder for screenshots"),
                VIDEOS_DIR => (library::Folder::Videos, "Folder for videos"),
                _ => (library::Folder::Backup, "Folder that gets a copy of starred clips"),
            };
            if let Some(path) = library::pick_folder(main, title) {
                library::set_folder(folder, Some(&path));
                if id == VIDEOS_DIR {
                    // The recorder writes to the folder it started with.
                    video::shutdown();
                    app(|a| a.video.recording = None);
                    video::apply();
                    video::refresh();
                    redraw_all();
                }
            }
        }
        BACKUP_OFF => library::set_folder(library::Folder::Backup, None),
        UPLOAD_SETUP => {
            let now = library::discord_webhook().unwrap_or_default();
            if let Some(url) =
                input::ask_text("Discord webhook", "Paste the webhook URL from your Discord server settings.", &now)
            {
                library::set_discord_webhook(&url);
                video::forget_refusal();
                if library::discord_webhook().is_none() && app(|a| a.settings.auto_send) {
                    video::stop_sending();
                    store(|s| s.auto_send = false);
                    message("Automatic sending is off now, because no webhook is set.", MB_ICONINFORMATION);
                }
            }
        }
        AUTO_SEND if app(|a| a.settings.auto_send) => {
            video::stop_sending();
            store(|s| s.auto_send = false);
        }
        AUTO_SEND => start_auto_send(),
        n if (WEBHOOK_LIMIT..WEBHOOK_LIMIT + video::WEBHOOK_LIMITS.len() as i32).contains(&n) => {
            let limit = (n - WEBHOOK_LIMIT) as usize;
            store(|s| s.webhook_limit = limit);
            video::forget_refusal();
            message(&compression_warning(limit), MB_ICONINFORMATION);
        }
        BATCH_CLIP => {
            store(|s| s.batch_clip = !s.batch_clip);
            if app(|a| a.settings.batch_clip) {
                message(
                    "Each upload to Discord will replace what you copied with all the clip links. \
                    Turn this off to keep your clipboard. \"Copy clip links\" always works.",
                    MB_ICONINFORMATION,
                );
            }
        }
        COPY_LINKS => video::copy_batch_links(),
        COPY_BATCH => video::copy_batch_files(),
        NEW_BATCH => {
            let clips = library::batch().len();
            if clips == 0 {
                message("The batch is already empty.", MB_ICONINFORMATION);
            } else if message(
                &format!(
                    "Start a new batch?\n\nThis clears the list. Clips: {clips}. Saved links: {}. \
                    Your clips stay on this PC, and sent clips stay in Discord.",
                    library::batch_links().len()
                ),
                MB_YESNO | MB_ICONQUESTION,
            ) == IDYES
            {
                library::clear_batch(clips);
            }
        }
        n if (MONITOR..MONITOR + 8).contains(&n) => {
            store(|s| s.monitor = (n - MONITOR) as u32);
            video::apply();
        }
        n if (CODEC..CODEC + video::CODECS.len() as i32).contains(&n) => {
            let pick = (n - CODEC) as usize;
            if video::codec_available(pick) {
                store(|s| s.codec = pick);
                video::apply();
                redraw_all();
            } else {
                // Leave the choice on what really runs instead of showing a codec this PC cannot encode.
                message(&format!("{} cannot be encoded on this PC. The choice stays H.264.", video::CODECS[pick]), MB_ICONINFORMATION);
            }
        }
        n if (QUALITY..QUALITY + video::QUALITY.len() as i32).contains(&n) => {
            store(|s| s.quality = (n - QUALITY) as usize);
            video::remember_profile();
            video::apply();
            redraw_all();
        }
        n if (LIMIT..LIMIT + LIMITS.len() as i32).contains(&n) => {
            store(|s| s.limit_gb = LIMITS[(n - LIMIT) as usize]);
        }
        NOTIFY => {
            store(|s| s.notify = !s.notify);
            apply_tray();
        }
        TRAY => {
            store(|s| s.tray = !s.tray);
            apply_tray();
        }
        STARTUP => {
            let on = !settings::starts_with_windows();
            if !settings::set_start_with_windows(on) {
                message("Windows did not allow changing the startup setting.", MB_ICONERROR);
            } else if on {
                // Starting hidden only makes sense with a tray icon.
                store(|s| s.tray = true);
                apply_tray();
            }
        }
        SEPARATE_MIC => {
            store(|s| s.separate_mic = !s.separate_mic);
            video::apply();
        }
        COUNTDOWN => store(|s| s.countdown = !s.countdown),
        CHECK_UPDATE => update::check(main, true),
        AUTO_UPDATE => store(|s| s.auto_update = !s.auto_update),
        SHOW => show_window(),
        EXIT => {
            if may_discard() {
                unsafe { DestroyWindow(main) };
            }
        }
        n if (OUTLINE_COLOR..OUTLINE_COLOR + COLORS.len() as i32).contains(&n) => store(|s| {
            s.outline_color = (n - OUTLINE_COLOR) as usize;
            s.outline = true;
        }),
        _ => {}
    }
}

fn apply_tray() {
    let (main, on) = app(|a| (a.main, a.settings.tray || a.settings.notify || a.settings.autostart));
    tray::show(main, on);
}

fn tray_menu() {
    let entries = [
        item(NEW, "New snip", false),
        item(SHOW, "Open ScreenRust", false),
        Entry::Line,
        item(EXIT, "Exit", false),
    ];
    let pick = menu(None, &entries);
    if pick > 0 {
        command(pick);
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if canvas::mouse(hwnd, msg, wp, lp) {
            return 0;
        }
        match msg {
            WM_COMMAND => command((wp & 0xFFFF) as i32),
            WM_DRAWITEM => {
                draw_button(&*(lp as *const DRAWITEMSTRUCT));
                return 1;
            }
            WM_HOTKEY => match wp {
                0 => new_snip(true),
                1 => video::save_clip(),
                2 => video::toggle_recording(),
                _ => video::toggle_mute(),
            },
            video::WM_VIDEO => video::handle(*Box::from_raw(lp as *mut video::Message)),
            WM_COPYDATA => {
                // Another launch hands its file over. Read it before anything can block.
                let data = &*(lp as *const COPYDATASTRUCT);
                if data.dwData == 1 && !data.lpData.is_null() {
                    let text = std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2);
                    let path = PathBuf::from(String::from_utf16_lossy(text));
                    open_path(&path);
                }
                return 1;
            }
            update::WM_UPDATE | update::WM_UPDATED => {
                update::handle(msg, lp);
                return 0;
            }
            tray::WM_TRAY => match lp as u32 & 0xFFFF {
                // Left click or a click on the notification.
                WM_LBUTTONUP | 0x0405 => show_window(),
                WM_RBUTTONUP => tray_menu(),
                _ => {}
            },
            hotkey::WM_RECORDED => {
                if wp != 0 {
                    let mut key = hotkey::Combo::default();
                    key.copy_from_slice(&(lp as i64).to_le_bytes()[..6]);
                    let which = app(|a| a.rebinding);
                    store(|s| match which {
                        1 => s.clip_key = key,
                        2 => s.record_key = key,
                        3 => s.mute_key = key,
                        4 => s.talk_key = key,
                        _ => s.key = key,
                    });
                    if which < 3 {
                        hotkey::bind(which, key);
                    }
                    video::apply();
                }
                repaint();
            }
            // Never keep swallowing keys once the user has switched away.
            WM_ACTIVATE if wp & 0xFFFF == 0 => cancel_recording(),
            WM_TIMER if wp == 1 => {
                KillTimer(hwnd, wp);
                overlay::start_capture();
            }
            WM_TIMER if wp == 3 => {
                video::watch_for_game();
                video::tick_age();
            }
            WM_TIMER if wp == video::PLAY_TIMER => video::tick(),
            WM_TIMER if wp == video::COUNTDOWN_TIMER => video::tick_countdown(),
            WM_TIMER if wp == 7 => video::tick_badge(),
            WM_TIMER => redraw_button(REC),
            WM_DROPFILES => {
                let drop = wp as HDROP;
                let mut name = [0u16; 1024];
                let len = DragQueryFileW(drop, 0, name.as_mut_ptr(), name.len() as u32) as usize;
                DragFinish(drop);
                if len > 0 {
                    open_path(Path::new(&String::from_utf16_lossy(&name[..len])));
                }
            }
            writer::WM_SAVE_FAILED => {
                let text = Box::from_raw(lp as *mut String);
                app(|a| a.dirty = true);
                message(&format!("Auto-save failed: {text}"), MB_ICONERROR);
            }
            WM_PAINT => canvas::paint(hwnd),
            WM_ERASEBKGND => return 1,
            WM_GETMINMAXINFO => {
                let info = &mut *(lp as *mut MINMAXINFO);
                // Larger text needs a larger window, but never one that a small screen cannot hold.
                let mut screen: MONITORINFO = zeroed();
                screen.cbSize = size_of::<MONITORINFO>() as u32;
                GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut screen);
                let room = screen.rcWork;
                let (dpi, scale) = app(|a| (a.dpi, a.scale.max(a.dpi)));
                let least = |size: i32, room: i32| (size * scale / 96).min(room * 9 / 10).max(size * dpi / 96);
                info.ptMinTrackSize = POINT {
                    x: least(MIN_WIDTH, room.right - room.left),
                    y: least(MIN_HEIGHT, room.bottom - room.top),
                };
            }
            WM_SHOWWINDOW if wp == 0 => {
                video::hidden();
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_SIZE if wp == SIZE_MINIMIZED as usize => video::hidden(),
            WM_SIZE => {
                layout();
                video::place_player();
                InvalidateRect(hwnd, null(), 0);
            }
            WM_EXITSIZEMOVE => remember_window(),
            WM_CLOSE => {
                remember_window();
                // Replay and recording must outlive a closed window.
                if app(|a| a.settings.tray || a.settings.replay || a.settings.autostart || a.video.recording.is_some()) {
                    ShowWindow(hwnd, SW_HIDE);
                } else if !app(|a| a.busy) && may_discard() {
                    DestroyWindow(hwnd);
                }
            }
            WM_DESTROY => {
                tray::show(hwnd, false);
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

fn build_controls(main: HWND, instance: HINSTANCE) {
    let font = ui::font(app(|a| a.scale), ui::Face::Body);
    for id in all_buttons() {
        unsafe {
            let c = CreateWindowExW(
                0, wide("BUTTON").as_ptr(), wide(&label(id)).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
                0, 0, 0, 0, main, id as usize as HMENU, instance, null(),
            );
            SendMessageW(c, WM_SETFONT, font as usize, 0);
            ui::track_hover(c);
        }
    }
    layout();
    update_enabled();
}

/// Ask Windows for dark popup menus. Uses uxtheme ordinal 135 (undocumented,
/// Windows 10 1903+); if it is missing, menus just stay light.
fn dark_menus() {
    unsafe {
        let dll = LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if let Some(f) = GetProcAddress(dll, 135 as *const u8) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(2); // force dark
        }
    }
}

/// Keyboard shortcuts, handled here so they work whichever control has focus.
fn shortcut(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || msg.hwnd.is_null() {
        return false;
    }
    let main = window();
    if unsafe { GetAncestor(msg.hwnd, GA_ROOT) } != main {
        return false;
    }
    let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
    let id = match (ctrl, msg.wParam as u16) {
        (true, 0x4E) => NEW,          // N
        (true, 0x4F) => OPEN,         // O
        (true, 0x53) => SAVE,         // S
        (true, 0x43) => COPY,         // C
        (true, 0x50) => PRINT,        // P
        (true, 0x5A) => UNDO,         // Z
        (true, 0x59) => REDO,         // Y
        (true, VK_OEM_PLUS | VK_ADD) => ZOOM_IN,
        (true, VK_OEM_MINUS | VK_SUBTRACT) => ZOOM_OUT,
        (true, 0x30) => ZOOM,         // 0
        (false, VK_F11) => FULLSCREEN,
        (false, VK_SPACE) if app(|a| a.video.trim.is_some()) => {
            video::play_pause();
            return true;
        }
        (true, 0x41) if app(|a| a.library() && a.video.trim.is_none()) => {
            video::select_all(); // Ctrl+A
            return true;
        }
        (false, VK_RETURN) if app(|a| a.library() && a.video.trim.is_none()) => {
            video::open_selected();
            return true;
        }
        (false, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) if app(|a| a.library() && a.video.trim.is_none()) => {
            let step = match msg.wParam as u16 {
                VK_LEFT => -1,
                VK_RIGHT => 1,
                VK_UP => -video::columns_now(),
                _ => video::columns_now(),
            };
            video::move_selection(step);
            return true;
        }
        (false, VK_ESCAPE) if app(|a| a.library() && a.video.trim.is_none() && !a.video.selected.is_empty()) => {
            video::select_none();
            return true;
        }
        (false, VK_ESCAPE) if app(|a| a.library() && a.video.trim.is_none() && !a.video.search.is_empty()) => {
            app(|a| a.video.search.clear());
            video::refresh();
            redraw_all();
            return true;
        }
        (false, VK_DELETE) => {
            if app(|a| a.library()) {
                video::delete();
            } else {
                delete_selected();
            }
            return true;
        }
        (false, VK_RETURN) if app(|a| a.cropping.is_some()) => {
            apply_crop();
            return true;
        }
        (false, VK_ESCAPE) if app(|a| a.cropping.is_some() || a.selected.is_some()) => {
            app(|a| {
                a.cropping = None;
                a.selected = None;
            });
            repaint();
            return true;
        }
        (false, VK_ESCAPE) if app(|a| a.fullscreen) => FULLSCREEN,
        _ => return false,
    };
    command(id);
    true
}

fn main() {
    // A crash leaves a note, since a windowed app has no console.
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let text = format!("{info}\n{}", std::backtrace::Backtrace::force_capture());
        if let Some(dir) = std::env::var_os("APPDATA") {
            let file = PathBuf::from(&dir).join("ScreenRust").join("crash.txt");
            let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
            // Appended: an abort during unwinding must not hide the first panic.
            if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
                let _ = writeln!(log, "{text}\n-----------");
            }
        }
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let hidden = args.iter().any(|a| a == "--tray");
    let file = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from);
    unsafe {
        // One instance owns the shortcut and the tray: a second launch hands over and stops.
        let other = FindWindowW(wide("ScreenRust").as_ptr(), null());
        if !other.is_null() {
            if let Some(path) = &file {
                let mut text: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
                let data = COPYDATASTRUCT { dwData: 1, cbData: (text.len() * 2) as u32, lpData: text.as_mut_ptr().cast() };
                SendMessageW(other, WM_COPYDATA, 0, (&raw const data) as isize);
            }
            PostMessageW(other, WM_COMMAND, SHOW as usize, 0);
            SetForegroundWindow(other);
            return;
        }
        if hidden {
            // Started at logon: the desktop, and with it the screen, may not be ready yet.
            let began = std::time::Instant::now();
            while FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()).is_null() && began.elapsed().as_secs() < 120 {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32); // share and "Open with"
        dark_menus();
        gfx::gdiplus_start();
        let settings = Settings::load();
        let dpi = GetDpiForSystem() as i32;
        app(|a| {
            a.settings = settings;
            a.dpi = dpi;
            a.scale = dpi * settings.interface as i32 / 100;
            ui::set_scale(a.scale);
        });

        let instance = GetModuleHandleW(null());
        let classes: [(&str, WNDPROC); 2] =
            [("ScreenRust", Some(main_proc)), ("ScreenRustOverlay", Some(overlay::overlay_proc))];
        for (name, proc) in classes {
            let name = wide(name);
            let mut class: WNDCLASSW = zeroed();
            class.lpfnWndProc = proc;
            class.style = CS_DBLCLKS;
            class.hInstance = instance;
            class.lpszClassName = name.as_ptr();
            class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            class.hIcon = app_icon();
            RegisterClassW(&class);
        }

        // Reopen where it was, unless that monitor is gone.
        let [x, y, w, h] = settings.window;
        let saved = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let usable = w > 0 && !MonitorFromRect(&saved, MONITOR_DEFAULTTONULL).is_null();
        let (x, y, w, h) = if usable {
            (x, y, w, h)
        } else {
            (CW_USEDEFAULT, CW_USEDEFAULT, 940 * dpi / 96, 660 * dpi / 96)
        };
        let main = CreateWindowExW(
            0, wide("ScreenRust").as_ptr(), wide("ScreenRust").as_ptr(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x, y, w, h, null_mut(), null_mut(), instance, null(),
        );
        app(|a| a.main = main);
        let off: BOOL = 1; // no fade, so hiding before a capture is instant
        DwmSetWindowAttribute(main, DWMWA_TRANSITIONS_FORCEDISABLED as u32, (&raw const off).cast(), 4);
        let dark: BOOL = 1; // dark title bar (DWMWA_USE_IMMERSIVE_DARK_MODE)
        DwmSetWindowAttribute(main, 20, (&raw const dark).cast(), 4);
        build_controls(main, instance);
        DragAcceptFiles(main, 1);
        apply_tray();
        if hidden {
            tray::show(main, true); // never run with no way in
        }
        if !hotkey::install(main, settings.key) {
            message("The screenshot shortcut could not be set up. New snip still works.", MB_ICONWARNING);
        }
        library::migrate(); // files from earlier versions go into the new folders
        video::check_codec(); // a saved codec this PC cannot encode would only lie in the menus
        if settings.auto_update {
            update::check(main, false);
        }
        video::apply();
        std::thread::spawn(popup::load_sound); // so the first clip does not wait for it
        SetTimer(main, 7, 1000, None); // the clip timer over the game
        SetTimer(main, 3, 3000, None); // watches for a fullscreen game when asked to
        if app(|a| a.settings.video) {
            video::refresh();
        }
        if !hidden {
            ShowWindow(main, if settings.maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
        }
        if let Some(path) = file {
            open_path(&path);
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // IsDialogMessageW gives Tab and Space navigation across the toolbar.
            if !shortcut(&msg) && IsDialogMessageW(main, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        video::shutdown();
        // The player waits for its own threads. Left to the very end of the program, when Windows
        // has already stopped them, it would wait forever and keep the exe locked.
        let trim = app(|a| a.video.trim.take());
        drop(trim);
        writer::finish();
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    fn white(w: i32, h: i32) -> Bitmap {
        let b = Bitmap::new(w, h);
        b.draw(|dc| unsafe { PatBlt(dc, 0, 0, w, h, WHITENESS) });
        b
    }

    fn label_for_preview(id: i32) -> &'static str {
        match id {
                        TAB_SHOTS => "Screenshot", TAB_VIDEO => "Video", REC => "Record", REPLAY => "Replay",
                        LENGTH => "Clip 30 s", RESOLUTION => "720p", RATE => "30 fps", SOUND => "Sound", MIC => "Mic", PLAY => "Watch", GALLERY => "Gallery", TARGET => "Whole screen", FILTER => "All games", RENAME => "Rename", MERGE => "Merge",
                        COPY_FILE => "Copy file", STAR => "Star", COMPRESS => "Compress", UPLOAD => "Upload",
                        MUTE_CLIP => "Mute", TRIM_CANCEL => "Back", PLAY_PAUSE => "Play", TRIM_CUT => "Cut out", TRIM_UNDO => "Undo cut", TRIM_SOUND => "Sound", TRIM_SAVE => "Save trimmed",
                        DELETE => "Delete", VIDEO_FOLDER => "Open folder",
                        NEW => "New snip", MODE => "Rectangle", DELAY => "No delay", OPEN => "Open",
                        SAVE => "Save as", COPY => "Copy", SHARE => "Share", MORE => "More",
                        AUTOCOPY => "Auto-copy", AUTOSAVE => "Auto-save", UNDO => "Undo", REDO => "Redo",
                        ZOOM_OUT => "-", ZOOM => "Fit", ZOOM_IN => "+", PEN => "Pen", PENCIL => "Pencil",
                        HIGHLIGHT => "Marker", ERASER => "Eraser", SHAPES => "Shapes", COLOR => "Red",
                        SIZE => "4 px", GUIDES => "Guides",
                        SEARCH => "Search", SORT => "Newest", VOLUME => "100%", SPEED => "1x", STEP => "Step", GIF => "GIF", CAPTION => "Caption", _ => "Crop",
                    }
    }

    /// Renders the whole window and the snip bar to PNG files without opening anything,
    /// and times the pieces of a snip.
    #[test]
    #[ignore]
    fn render_previews() {
        gfx::gdiplus_start();
        let out = PathBuf::from(std::env::var_os("PREVIEW_DIR").expect("PREVIEW_DIR"));
        let p = doc::pt;
        let client = RECT { left: 0, top: 0, right: 1090, bottom: 620 };
        let window = |a: &mut App, name: &str| {
            a.layout = layout::compute(client, 96, page(a));
            let frame = canvas::compose(a, client);
            frame.draw(|dc| {
                for (id, r) in layout::compute(client, 96, page(a)).buttons {
                    let label = label_for_preview(id);
                    let state = ui::State { disabled: a.doc.is_none() && !matches!(id, NEW | MODE | DELAY | OPEN | MORE | AUTOCOPY | AUTOSAVE), ..Default::default() };
                    ui::button(dc, r, kind(a, id), label, state, 96);
                }
            });
            gfx::save(&frame, &out.join(name)).unwrap();
        };
        let mut a = new_app();
        window(&mut a, "empty.png");
        let mut d = Doc::new(white(640, 400));
        d.items.push(Item::Shape { kind: ShapeKind::Arrow, argb: COLORS[3].1, fill: None, width: 6.0, a: p(80, 300), b: p(300, 120) });
        d.items.push(Item::Stroke { ink: Ink::Highlighter, argb: 0x66FFD800, width: 24.0, pts: vec![p(320, 200), p(560, 210)] });
        a.view = Some(d.render());
        a.doc = Some(d);
        window(&mut a, "editor.png");
        a.settings.video = true;
        window(&mut a, "video_empty.png");
        for (i, name) in ["Clip_2026-12-16_21-50-19-677", "Recording_2026-12-16_20-02-11-001"].iter().enumerate() {
            a.video.clips.push(video::Clip { path: PathBuf::from(format!("{name}.mp4")), bytes: 4_200_000 * (i as u64 + 1), starred: i == 0 });
        }
        a.video.selected = [0, 1].into();
        window(&mut a, "video.png");
        for i in 0..40 {
            a.video.clips.push(video::Clip { path: PathBuf::from(format!("Clip {i}.mp4")), bytes: 4_200_000, starred: false });
        }
        window(&mut a, "video_scroll.png");
        a.settings.video = false;
        let small = RECT { left: 0, top: 0, right: 584, bottom: 380 };
        for (name, video) in [("small_shots.png", false), ("small_video.png", true)] {
            a.settings.video = video;
            a.layout = layout::compute(small, 96, page(&a));
            let frame = canvas::compose(&mut a, small);
            frame.draw(|dc| {
                for (id, r) in a.layout.buttons.clone() {
                    ui::button(dc, r, kind(&a, id), label_for_preview(id), ui::State::default(), 96);
                }
            });
            gfx::save(&frame, &out.join(name)).unwrap();
        }
        a.settings.video = false;

        let shot = white(1920, 1080);
        let bar = overlay::bar_rects(p(0, 0), 1920, 96);
        let dim = overlay::dimmed(&shot);
        let back = dim.copy();
        let mut snip = overlay::Snip {
            shot, dim, windows: vec![], start: None, cursor: p(bar[2].left + 5, bar[2].top + 5), lasso: vec![], bar, back,
        };
        let full = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        overlay::compose(&snip, settings::RECT_MODE, 96, full);
        gfx::save(&snip.back, &out.join("snipbar.png")).unwrap();

        // Cost of one mouse-move frame: whole screen against only the changed part.
        snip.start = Some(p(500, 300));
        snip.cursor = p(800, 500);
        let time = |clip: RECT| {
            let mut all: Vec<u128> = (0..21)
                .map(|_| {
                    let t = std::time::Instant::now();
                    overlay::compose(&snip, settings::RECT_MODE, 96, clip);
                    snip.back.draw(|dc| unsafe { GetPixel(dc, 0, 0) }); // flush GDI
                    t.elapsed().as_micros()
                })
                .collect();
            all.sort();
            all[10]
        };
        println!("frame: whole screen {} us, changed area {} us", time(full), time(RECT { left: 492, top: 292, right: 808, bottom: 508 }));
    }
}
