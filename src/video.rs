//! The library pages (videos and screenshots) with multi-select, and the video controls.
use crate::gfx::{Bitmap, wide};
use crate::record::{self, Command, Config, Event, Recorder};
use crate::{App, app, gpu, hotkey, library, media, player::Player, popup, tray, ui};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}};
use std::{ptr::null, ptr::null_mut, time::Instant};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::DataExchange::*, System::Memory::*, System::Threading::*,
    UI::Controls::Dialogs::*, UI::Input::KeyboardAndMouse::*, UI::Shell::*, UI::WindowsAndMessaging::*,
};

/// Posted to the window by worker threads; lParam owns a `Box<Message>`.
pub const WM_VIDEO: u32 = WM_APP + 4;
pub const CLIP_LENGTHS: [u32; 5] = [15, 30, 60, 120, 300]; // seconds
pub const CODECS: [&str; 3] = ["H.264 (plays everywhere)", "H.265 / HEVC (smaller)", "AV1 (newest cards)"];
pub const QUALITY_NAMES: [&str; 3] = ["Standard", "High", "Smaller"];
pub const QUALITY: [f64; 3] = [1.0, 1.5, 0.65]; // bitrate for each of QUALITY_NAMES
pub const SORTS: [&str; 5] = ["Newest first", "Oldest first", "Largest first", "Smallest first", "Name"];
pub const SORTS_SHORT: [&str; 5] = ["Newest", "Oldest", "Largest", "Smallest", "Name"];

/// The codec at a menu index.
pub fn codec_at(index: usize) -> crate::encoder::Codec {
    use crate::encoder::Codec;
    [Codec::H264, Codec::Hevc, Codec::Av1][index.min(2)]
}

/// Whether this PC can encode the codec at a menu index.
pub fn codec_available(index: usize) -> bool {
    crate::encoder::available(codec_at(index))
}

/// Forget a saved codec this PC cannot encode, so the menus match what runs.
pub fn check_codec() {
    if !codec_available(app(|a| a.settings.codec)) {
        app(|a| {
            a.settings.codec = 0;
            a.settings.store();
        });
    }
}
const DISCORD_BYTES: u64 = 19_500_000; // the free limit is 20 MB
/// What a webhook may send, in MB, by the boost level of its server. Nitro belongs to a user, so it does not count.
pub const WEBHOOK_LIMITS: [(u64, &str); 3] =
    [(20, "No boosts, level 1, or not sure: 20 MB"), (50, "Level 2: 50 MB"), (100, "Level 3: 100 MB")];
const TOO_BIG: &str = "The file is too large for this Discord server.";
/// The smallest size Discord refused, so the next clip is not sent for nothing.
static REFUSED: AtomicU64 = AtomicU64::new(u64::MAX);
/// Off stops the clips that still wait to be sent.
static SENDING: AtomicBool = AtomicBool::new(false);
const CARD: (i32, i32) = (192, 150); // logical card size
const THUMB: (i32, i32) = (192, 108);
const THUMBS_KEPT: usize = 1000; // in memory, 80 KB each; more than the largest screen shows
const THUMB_DIR: &str = "thumbs-192"; // named for the size, so older, smaller ones are not used
const MAX_GIF_FRAMES: usize = 600; // keeps a long range from making a huge file
const RECORD_TIMER: usize = 2;
pub const PLAY_TIMER: usize = 4;

pub enum Message {
    Recorder(Event),
    Thumbnail(PathBuf, Option<Bitmap>, f64),
    /// A trim or shrink finished.
    Exported(Result<PathBuf, String>),
    Uploaded(usize, Vec<(PathBuf, Result<String, String>)>),
    /// An automatic upload ended: the link, and the bytes of the clip and of what was sent.
    Sent(PathBuf, Result<(String, u64, u64), String>),
    BackedUp(Result<(), String>),
    TrimFrames(Vec<Bitmap>),
}

pub struct Clip {
    pub path: PathBuf,
    pub bytes: u64,
    pub starred: bool,
}

/// Words drawn over the picture for part of a clip.
pub struct Caption {
    pub text: String,
    pub from: f64,
    pub to: f64,
    pub position: usize, // 0 top, 1 middle, 2 bottom
}

/// What the mouse holds on the timeline.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
    Head, // scrubbing: the clip follows the mouse
    From,
    To,
}

/// The player: it opens to watch, and only after `start_trim` can it change what is kept.
pub struct Trim {
    pub path: PathBuf,
    pub length: f64,
    pub from: f64,
    pub to: f64,
    frames: Vec<Bitmap>,
    player: Option<Player>,
    at: f64,            // playback position
    drag: Option<Grip>,
    pub trimming: bool, // the handles and the trim buttons are shown
    size: (u32, u32),   // the video's own shape
    fps: f64,           // the video's own speed, for frame steps
    cuts: Vec<(f64, f64)>, // parts to leave out, inside from..to
    pub captions: Vec<Caption>,
    pub sound: bool, // the saved file keeps the sound
}

#[derive(Default)]
pub struct State {
    recorder: Option<Recorder>,
    running: Option<Config>,
    pub recording: Option<Instant>,
    pub clips: Vec<Clip>,
    thumbs: HashMap<PathBuf, (Option<Bitmap>, f64)>,
    pub selected: BTreeSet<usize>,
    anchor: usize,                                // where a Shift range starts
    pub gallery: bool,                            // the grid shows screenshots
    pub band: Option<(POINT, POINT)>,             // the box being dragged
    press: Option<(POINT, Option<usize>, BTreeSet<usize>)>, // mouse down: where, card, selection before
    queue: VecDeque<(PathBuf, usize)>,            // files still to compress, and the level
    skipped: Vec<String>,                         // files of this batch that could not be read
    last_clip: Option<std::time::SystemTime>,     // newest replay clip (not manual recordings)
    age_shown: String,                            // the "last clip" text as last drawn
    scroll: i32,
    grab: Option<i32>, // scrollbar being dragged: how far below its top the mouse holds it
    pub trim: Option<Trim>,
    pub busy: Option<&'static str>, // what a worker thread is doing
    pub auto: bool,                 // replay switched on because a game is fullscreen
    pub countdown: Option<Instant>,  // counting down before a manual recording starts
    away: u32,                      // checks since the game was last seen
    warned: bool,                   // the storage limit warning was shown
    pub window: isize,              // a window picked to record; 0 for none
    game: isize,                    // the game window last seen
    pub filter: Option<String>,     // show only this game's clips
    pub games: Vec<String>,
    pub search: String, // only files whose name contains this
    pub sort: usize,    // index into SORTS
}

fn window() -> HWND {
    app(|a| a.main)
}

/// Run `work` off the UI thread and post its message to the window.
fn background(work: impl FnOnce() -> Message + Send + 'static) {
    let target = window() as isize;
    std::thread::spawn(move || post(target, work()));
}

fn post(window: isize, message: Message) {
    let boxed = Box::into_raw(Box::new(message));
    unsafe {
        if PostMessageW(window as HWND, WM_VIDEO, 0, boxed as isize) == 0 {
            drop(Box::from_raw(boxed));
        }
    }
}

// ---------------------------------------------------------------- recording

fn config(a: &App) -> Config {
    let s = a.settings;
    Config { resolution: s.resolution, rate: s.rate, sound: s.sound, mic: s.mic, keep: CLIP_LENGTHS[s.length],
        monitor: s.monitor, window: target(a), app_sound: s.app_sound, exact: s.exact, favor_recording: s.favor_recording,
        codec: s.codec, quality: s.quality, separate_mic: s.separate_mic,
        border: if gpu::windows_11() { s.capture_border } else { !s.cut_window },
    }
}

/// The window being recorded, or 0 for the whole screen.
fn target(a: &App) -> isize {
    if a.settings.follow_game { a.video.game } else { a.video.window }
}

/// Following a game records nothing until one has been seen: falling back to the
/// whole screen could capture exactly what window recording is meant to keep out.
fn has_target(a: &App) -> bool {
    !a.settings.follow_game || a.video.game != 0
}

/// Volumes, mute and push-to-talk apply at once, without restarting the recorder.
pub fn apply_mic() {
    let s = app(|a| a.settings);
    record::GAME_VOLUME.store(s.game_volume, Relaxed);
    record::MIC_VOLUME.store(s.mic_volume, Relaxed);
    let mut keys = [0u8; 8];
    if s.talk {
        keys[..6].copy_from_slice(&s.talk_key);
    }
    record::TALK_KEYS.store(u64::from_le_bytes(keys), Relaxed);
    hotkey::bind(3, if s.mic { s.mute_key } else { hotkey::Combo::default() });
}

pub fn toggle_mute() {
    let muted = !record::MIC_MUTED.load(Relaxed);
    record::MIC_MUTED.store(muted, Relaxed);
    let (main, dpi, beep) = app(|a| (a.main, a.scale, a.settings.clip_sound));
    popup::show(main, if muted { "Mic muted" } else { "Mic on" }, dpi);
    if beep {
        popup::play_sound();
    }
}

/// Title of the window, or "" if it has none.
fn title(window: isize) -> String {
    let mut text = [0u16; 200];
    let len = unsafe { GetWindowTextW(window as HWND, text.as_mut_ptr(), text.len() as i32) }.max(0);
    String::from_utf16_lossy(&text[..len as usize])
}

/// The game or app name that goes into a new file's name.
fn name_now() -> String {
    let window = app(|a| target(a));
    let window = if window != 0 { window } else { game_in_front().unwrap_or(0) };
    library::label(&title(window))
}

/// Visible top-level windows with a title, for the "what to record" menu.
pub fn open_windows() -> Vec<(isize, String)> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> i32 {
        unsafe {
            let ex = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            if IsWindowVisible(window) != 0 && ex & WS_EX_TOOLWINDOW == 0 && GetWindow(window, GW_OWNER).is_null() {
                let name = title(window as isize);
                if !name.is_empty() && name != "Program Manager" && !name.starts_with("ScreenRust") {
                    (*(list as *mut Vec<(isize, String)>)).push((window as isize, name));
                }
            }
            1
        }
    }
    let mut all: Vec<(isize, String)> = Vec::new();
    unsafe { EnumWindows(Some(add), (&raw mut all) as LPARAM) };
    // Games you play often come first in the list.
    let usual = library::usual_games();
    all.sort_by_key(|(w, _)| process_name(*w).and_then(|e| usual.iter().position(|g| *g == e)).unwrap_or(usize::MAX));
    all.truncate(20);
    all
}

/// Use a game's saved picture settings, if it has any.
fn apply_profile(game_window: isize) {
    let Some(exe) = process_name(game_window) else { return };
    let Some(profile) = library::profile(&exe) else { return };
    let changed = app(|a| {
        let now = (a.settings.resolution, a.settings.rate, a.settings.quality);
        if now == profile {
            return false;
        }
        (a.settings.resolution, a.settings.rate, a.settings.quality) = profile;
        a.settings.store();
        true
    });
    if changed {
        apply();
        crate::redraw_all();
    }
}

/// Keep the current picture settings for the game being played.
pub fn remember_profile() {
    let game = app(|a| if a.settings.follow_game { a.video.game } else { 0 });
    if game == 0 {
        return;
    }
    let Some(exe) = process_name(game) else { return };
    let (resolution, rate, quality) = app(|a| (a.settings.resolution, a.settings.rate, a.settings.quality));
    library::set_profile(&exe, resolution, rate, quality);
}

pub fn pick_target(window: isize, follow_game: bool) {
    // Picking a game once is enough to find it again, even in a window.
    if let Some(exe) = process_name(window)
        && maybe_game(&exe)
    {
        library::remember_game(&exe);
    }
    app(|a| {
        a.video.window = window;
        a.video.game = 0;
        a.settings.follow_game = follow_game;
        a.settings.store();
    });
    watch_for_game();
    apply();
    crate::redraw_all();
}

pub fn target_label() -> String {
    let (follow, window, game) = app(|a| (a.settings.follow_game, a.video.window, a.video.game));
    match (follow, window) {
        (true, _) => match game {
            0 => "Current game".into(),
            g => title(g).chars().take(14).collect(),
        },
        (false, 0) => "Whole screen".into(),
        (false, w) => title(w).chars().take(14).collect(),
    }
}

/// Replay is on by the switch, or because a game is running and auto-start is set.
fn replaying(a: &App) -> bool {
    a.settings.replay || a.video.auto
}

/// Programs that go fullscreen or fill the screen without being games.
const NOT_GAMES: &[&str] = &[
    "chrome", "firefox", "msedge", "librewolf", "brave", "opera", "explorer", "vlc", "mpc-hc64", "discord",
    "powerpnt", "claude", "video.ui", "windowsterminal", "conhost", "cmd", "pwsh", "powershell", "code",
    "notepad", "devenv", "idea64", "pycharm64", "sublime_text", "wezterm", "alacritty", "spotify", "teams",
    "slack", "zoom",
];

/// Whether an exe name could be a game at all.
fn maybe_game(name: &str) -> bool {
    !name.is_empty() && !name.starts_with("screenrust") && !NOT_GAMES.contains(&name)
}

/// Whether the window in front looks like a game.
pub fn looks_like_game(exe: &str, fullscreen: bool) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    fullscreen && maybe_game(name)
}

/// The exe name of a window's process, lowercased and without ".exe".
fn process_name(window: isize) -> Option<String> {
    use windows_sys::Win32::System::Threading::*;
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window as HWND, &mut id);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&name[..len as usize]);
        let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_lowercase();
        Some(file.strip_suffix(".exe").unwrap_or(&file).to_string())
    }
}

/// The game in front: a fullscreen one, or one you play often, even in a window.
fn game_in_front() -> Option<isize> {
    unsafe {
        let front = GetForegroundWindow();
        if front.is_null() || front == GetDesktopWindow() || front == GetShellWindow() {
            return None;
        }
        let exe = process_name(front as isize)?;
        let mut frame: RECT = std::mem::zeroed();
        // A maximized window leaves the taskbar showing, so allow a little less than all.
        const GAME_SCREEN: i64 = 85;
        let big = GetWindowRect(front, &mut frame) != 0
            && gpu::monitors().iter().any(|m| gpu::covers_most(m, &windows::Win32::Foundation::RECT {
                left: frame.left, top: frame.top, right: frame.right, bottom: frame.bottom,
            }, GAME_SCREEN));
        if looks_like_game(&exe, big) || library::usual_games().contains(&exe) {
            library::remember_game(&exe);
            return Some(front as isize);
        }
        None
    }
}

/// "2 min ago", "1 h 5 min ago", "3 days ago".
pub fn ago(seconds: u64) -> String {
    match seconds {
        0..5 => "just now".into(),
        5..60 => format!("{seconds} s ago"),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h {} min ago", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{} days ago", seconds / 86400),
    }
}

fn last_clip_text(a: &App) -> String {
    match a.video.last_clip.and_then(|t| t.elapsed().ok()) {
        Some(since) => format!("Last replay clip: {}", ago(since.as_secs())),
        None => "No replay clip yet".into(),
    }
}

/// The timer over the recorded window: only while replay runs and that window is the one in front.
pub fn tick_badge() {
    let (over, text, dpi, dim) = app(|a| {
        let live = a.settings.badge != 0 && a.video.recorder.is_some();
        let text = match a.video.last_clip.and_then(|t| t.elapsed().ok()) {
            Some(since) => format!("Clip {}", ago(since.as_secs())),
            None => "No clip yet".into(),
        };
        (if live { target(a) } else { 0 }, text, a.scale, a.settings.badge == 2)
    });
    let window = over as HWND;
    let in_front = over != 0 && unsafe { GetForegroundWindow() == window && IsIconic(window) == 0 };
    if in_front {
        popup::badge(window, &text, dpi, dim);
    } else {
        popup::hide_badge();
    }
}

/// Redraw the status line when its words changed, so the age keeps counting.
pub fn tick_age() {
    let changed = app(|a| {
        if !a.settings.video || a.video.trim.is_some() {
            return false;
        }
        let now = last_clip_text(a);
        std::mem::replace(&mut a.video.age_shown, now.clone()) != now
    });
    if changed {
        let area = content_area();
        let strip = RECT { top: area.bottom - app(|a| 28 * a.scale / 96), ..area };
        unsafe { InvalidateRect(window(), &strip, 0) };
    }
}

/// Called every few seconds: auto-start, following the game, and noticing closed windows.
pub fn watch_for_game() {
    let (autostart, follow, window) = app(|a| (a.settings.autostart, a.settings.follow_game, a.video.window));
    let seen = if autostart || follow { game_in_front() } else { None };
    let mut changed = app(|a| {
        let v = &mut a.video;
        v.away = if seen.is_some() { 0 } else { v.away.saturating_add(1) };
        // Stay on through a minute of alt-tabbing, so the buffer is not thrown away.
        let on = autostart && (seen.is_some() || (v.auto && v.away < 20));
        std::mem::replace(&mut v.auto, on) != on
    });
    let found = app(|a| match seen {
        Some(game) if follow && game != a.video.game => {
            a.video.game = game;
            Some(game)
        }
        _ => None,
    });
    if let Some(game) = found {
        apply_profile(game);
        changed = true;
    }
    // Start as soon as a minimised target is restored.
    let idle = app(|a| (a.video.running.is_none() && (replaying(a) || a.video.recording.is_some()) && has_target(a)).then(|| target(a)));
    changed |= idle.is_some_and(|w| w != 0 && unsafe { IsWindow(w as HWND) != 0 && IsIconic(w as HWND) == 0 });
    // A closed window cannot be recorded any more.
    let gone = |w: isize| w != 0 && unsafe { IsWindow(w as HWND) } == 0;
    if gone(app(|a| a.video.game)) {
        app(|a| a.video.game = 0);
        changed = true;
    }
    if gone(window) {
        app(|a| {
            a.video.window = 0;
            a.settings.replay = false;
        });
        let dpi = app(|a| a.scale);
        popup::show(crate::window(), "Recorded window closed. Replay is off.", dpi);
        changed = true;
    }
    if changed {
        apply();
        crate::redraw_all();
    }
}

/// Start, stop or restart the capture thread to match the settings.
pub fn apply() {
    let (wanted, running, main, replay, key, record_key, recording) = app(|a| {
        let alive = a.video.recorder.as_ref().is_some_and(Recorder::alive);
        let wanted = ((replaying(a) || a.video.recording.is_some()) && has_target(a)).then(|| config(a));
        (
            wanted, a.video.running.filter(|_| alive), a.main, replaying(a),
            a.settings.clip_key, a.settings.record_key, a.video.recording.is_some(),
        )
    });
    // The clip key is only taken over while there is something to clip.
    hotkey::bind(1, if replay { key } else { hotkey::Combo::default() });
    hotkey::bind(2, record_key);
    apply_mic();
    // A minimised window has no picture to size the video from: wait until it is restored.
    // (A recorder already running keeps going and repeats the last frame.)
    let waiting = running.is_none() && wanted.is_some_and(|c| c.window != 0 && unsafe { IsIconic(c.window as HWND) } != 0);
    let wanted = wanted.filter(|_| !waiting);
    // Settings changed mid-recording wait until it ends.
    if wanted != running && !(recording && running.is_some()) {
        let old = app(|a| a.video.recorder.take());
        drop(old); // waits for the thread, which saves anything unfinished
        let recorder = wanted.map(|config| {
            let target = main as isize;
            Recorder::start(config, library::videos(), move |e| post(target, Message::Recorder(e)))
        });
        app(|a| {
            a.video.recorder = recorder;
            a.video.running = wanted;
        });
    }
    if replay {
        tray::show(main, true);
    }
}

pub const COUNTDOWN_TIMER: usize = 8;

pub fn toggle_recording() {
    if app(|a| a.video.countdown.is_some()) {
        // A second press during the countdown calls it off.
        app(|a| a.video.countdown = None);
        unsafe { KillTimer(window(), COUNTDOWN_TIMER) };
        crate::redraw_all();
        return;
    }
    if app(|a| a.video.recording.is_some()) {
        let name = name_now();
        app(|a| {
            a.video.recording = None;
            if let Some(r) = &a.video.recorder {
                r.send(Command::Stop(name));
            }
        });
        unsafe { KillTimer(window(), RECORD_TIMER) };
        // With replay off the thread ends here, saving the recording on its way out.
        apply();
    } else {
        if !app(|a| has_target(a)) {
            crate::message("No game found yet. Open a fullscreen game, or choose something else to record.", MB_ICONINFORMATION);
            return;
        }
        if app(|a| a.settings.countdown) {
            app(|a| a.video.countdown = Some(Instant::now()));
            unsafe { SetTimer(window(), COUNTDOWN_TIMER, 200, None) };
            crate::redraw_all();
            return;
        }
        begin_recording();
    }
    crate::redraw_all();
}

/// Start the recording itself, after any countdown.
fn begin_recording() {
    app(|a| a.video.recording = Some(Instant::now()));
    apply();
    app(|a| {
        if let Some(r) = &a.video.recorder {
            r.send(Command::Start);
        }
    });
    unsafe { SetTimer(window(), RECORD_TIMER, 500, None) };
    crate::redraw_all();
}

/// Called by the countdown timer: start at zero, else keep counting.
pub fn tick_countdown() {
    match app(|a| a.video.countdown.map(|t| 3u64.saturating_sub(t.elapsed().as_secs()))) {
        Some(0) => {
            app(|a| a.video.countdown = None);
            unsafe { KillTimer(window(), COUNTDOWN_TIMER) };
            begin_recording();
        }
        Some(_) => crate::redraw_button(crate::REC),
        None => {
            unsafe { KillTimer(window(), COUNTDOWN_TIMER) };
        }
    };
}

pub fn save_clip() {
    let name = name_now();
    let asked = app(|a| {
        let on = replaying(a);
        if on && let Some(r) = &a.video.recorder {
            r.send(Command::Clip(name));
        }
        on
    });
    if !asked {
        crate::message("Turn on Replay first. It keeps the last moments ready to save.", MB_ICONINFORMATION);
    }
}

pub fn record_label() -> String {
    app(|a| {
        if let Some(since) = a.video.countdown {
            return format!("Start in {}", 3u64.saturating_sub(since.elapsed().as_secs()));
        }
        match a.video.recording {
            Some(since) => {
                let s = since.elapsed().as_secs();
                format!("Stop {}:{:02}", s / 60, s % 60)
            }
            None => "Record".into(),
        }
    })
}

/// Stop capturing before the program exits, keeping an unfinished recording.
pub fn shutdown() {
    let recorder = app(|a| a.video.recorder.take());
    drop(recorder);
}

// ---------------------------------------------------------------- library

/// The files in `folder` with one of these extensions, newest first.
fn files(folder: &Path, wanted: &[&str]) -> Vec<(std::time::SystemTime, Clip)> {
    let stars = library::stars();
    let mut all: Vec<(std::time::SystemTime, Clip)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let meta = e.metadata().ok()?;
            let extension = path.extension()?.to_ascii_lowercase();
            wanted.iter().any(|w| extension == *w).then(|| {
                let starred = path.file_name().is_some_and(|n| stars.contains(n.to_string_lossy().as_ref()));
                (meta.modified().unwrap_or(std::time::UNIX_EPOCH), Clip { path, bytes: meta.len(), starred })
            })
        })
        .collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.0));
    all
}

/// Re-read the folder.
pub fn refresh() {
    let (gallery, search, sort) = app(|a| (a.video.gallery, a.video.search.to_lowercase(), a.video.sort));
    let folder = if gallery { library::screenshots() } else { library::videos() };
    let mut clips = files(&folder, if gallery { &["png", "jpg", "jpeg", "gif"] } else { &["mp4"] });
    match sort {
        1 => clips.reverse(),
        2 => clips.sort_by_key(|c| std::cmp::Reverse(c.1.bytes)),
        3 => clips.sort_by_key(|c| c.1.bytes),
        4 => clips.sort_by_key(|c| c.1.path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()),
        _ => {}
    }
    let game_of = |p: &Path| {
        let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        library::split_name(&stem).0.map(str::to_string)
    };
    let mut games: Vec<String> = clips.iter().filter_map(|c| game_of(&c.1.path)).collect();
    games.sort();
    games.dedup();
    let filter = app(|a| {
        a.video.games = games;
        a.video.filter = a.video.filter.take().filter(|f| a.video.games.contains(f));
        a.video.filter.clone()
    });
    // Replay clips only; a manual recording is not one. Counted before any game filter.
    if !gallery {
        let newest = clips
            .iter()
            .filter(|c| c.1.path.file_name().is_some_and(|n| n.to_string_lossy().contains("Clip_")))
            .map(|c| c.0)
            .max();
        app(|a| a.video.last_clip = newest);
    }
    clips.retain(|c| search.is_empty() || c.1.path.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&search)));
    clips.retain(|c| filter.is_none() || game_of(&c.1.path) == filter);
    app(|a| {
        let chosen: HashSet<PathBuf> =
            a.video.selected.iter().filter_map(|&i| a.video.clips.get(i)).map(|c| c.path.clone()).collect();
        // A file replaced by another of the same name has another picture and length.
        let sizes: HashMap<&Path, u64> = clips.iter().map(|c| (c.1.path.as_path(), c.1.bytes)).collect();
        for old in &a.video.clips {
            if sizes.get(old.path.as_path()) != Some(&old.bytes) {
                a.video.thumbs.remove(&old.path);
            }
        }
        a.video.clips = clips.into_iter().map(|c| c.1).collect();
        a.video.selected = (0..a.video.clips.len()).filter(|&i| chosen.contains(&a.video.clips[i].path)).collect();
        // A file that had no picture may have one now, such as a recording that has ended.
        a.video.thumbs.retain(|_, t| t.0.is_some());
    });
}

/// Files waiting for a thumbnail, the next one last, and whether a thread is loading them.
static WANTED: Mutex<(Vec<PathBuf>, bool)> = Mutex::new((Vec::new(), false));

/// Load thumbnails off the UI thread. The newest request goes first: its cards are on screen now.
fn load_thumbs(target: isize, missing: Vec<PathBuf>) {
    let mut wanted = WANTED.lock().unwrap();
    wanted.0.retain(|p| !missing.contains(p));
    wanted.0.extend(missing.into_iter().rev());
    if std::mem::replace(&mut wanted.1, true) {
        return;
    }
    drop(wanted);
    std::thread::spawn(move || {
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        let _ = media::startup();
        let mut cache = thumb_cache();
        loop {
            let mut wanted = WANTED.lock().unwrap();
            let Some(path) = wanted.0.pop() else {
                wanted.1 = false;
                return;
            };
            drop(wanted);
            let (image, about) = make_thumb(&path, &mut cache);
            post(target, Message::Thumbnail(path, image, about));
        }
    });
}

/// The window went out of sight: pause, and leave the processor to the game. Cards still
/// waiting for a picture ask again when they are next painted.
pub fn hidden() {
    pause();
    let waiting = std::mem::take(&mut WANTED.lock().unwrap().0);
    app(|a| forget_waiting(a, &waiting));
}

fn forget_waiting(a: &mut App, waiting: &[PathBuf]) {
    for path in waiting {
        a.video.thumbs.remove(path);
    }
}

/// The picture for a card and the value under it, kept on disk so the next run skips the decode.
fn make_thumb(path: &Path, cache: &mut HashMap<String, (PathBuf, f64)>) -> (Option<Bitmap>, f64) {
    let key = thumb_hash(path);
    if let Some((file, about)) = key.as_ref().and_then(|k| cache.get(k))
        && let Ok(image) = crate::gfx::load(file)
    {
        return (Some(image), *about);
    }
    let (image, about) = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
        let seconds = media::duration(path).unwrap_or(0.0);
        (media::thumbnail(path, (seconds / 2.0).min(1.0), THUMB.0, THUMB.1).ok(), seconds)
    } else {
        // Screenshots keep their shape; the number is width * 100000 + height.
        match crate::gfx::load(path) {
            Ok(full) => (Some(shrunk(&full)), full.w as f64 * 100_000.0 + full.ht as f64),
            Err(_) => (None, 0.0),
        }
    };
    if let (Some(image), Some(key)) = (&image, key) {
        let dir = library::data_dir().join(THUMB_DIR);
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(format!("{key}-{about}.png"));
        if crate::gfx::save(image, &file).is_ok() {
            cache.insert(key, (file, about));
        }
    }
    (image, about)
}

/// A thumbnail kept between runs, so a big library opens fast. The file name holds
/// the source file's stamp and the value shown under the card.
fn thumb_hash(path: &Path) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    (mtime, meta.len()).hash(&mut hasher);
    Some(format!("{:x}", hasher.finish()))
}

/// Kept thumbnails by their hash, with the value shown under each. Only the newest are kept.
fn thumb_cache() -> HashMap<String, (PathBuf, f64)> {
    const KEEP: usize = 1000;
    let _ = std::fs::remove_dir_all(library::data_dir().join("thumbs")); // from before 15.9
    let mut all: Vec<_> = std::fs::read_dir(library::data_dir().join(THUMB_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (hash, rest) = name.split_once('-')?;
            let about = rest.strip_suffix(".png")?.parse().ok()?;
            Some((e.metadata().ok()?.modified().ok()?, hash.to_string(), (e.path(), about)))
        })
        .collect();
    all.sort_by_key(|t| std::cmp::Reverse(t.0));
    for old in all.split_off(all.len().min(KEEP)) {
        let _ = std::fs::remove_file(&old.2.0);
    }
    all.into_iter().map(|(_, hash, kept)| (hash, kept)).collect()
}

/// A thumbnail-sized copy with the picture's own shape, on black.
fn shrunk(full: &Bitmap) -> Bitmap {
    let out = Bitmap::new(THUMB.0, THUMB.1);
    let k = (THUMB.0 as f64 / full.w as f64).min(THUMB.1 as f64 / full.ht as f64).min(1.0);
    let (w, h) = (((full.w as f64 * k) as i32).max(1), ((full.ht as f64 * k) as i32).max(1));
    out.draw(|dc| {
        ui::fill(dc, &RECT { left: 0, top: 0, right: THUMB.0, bottom: THUMB.1 }, 0xFF000000);
        full.draw(|src| unsafe {
            SetStretchBltMode(dc, HALFTONE);
            StretchBlt(dc, (THUMB.0 - w) / 2, (THUMB.1 - h) / 2, w, h, src, 0, 0, full.w, full.ht, SRCCOPY);
        });
    });
    out
}

/// How many cards fit in a row right now.
pub fn columns_now() -> i32 {
    let area = content_area();
    app(|a| columns(area, a.scale) as i32)
}

/// Move the selection like the arrow keys: by one card, or by a row.
pub fn move_selection(step: i32) {
    let area = content_area();
    let (len, current) = app(|a| (a.video.clips.len(), a.video.selected.iter().next().copied()));
    if len == 0 {
        return;
    }
    let next = ((current.unwrap_or(0) as i32) + step).clamp(0, len as i32 - 1) as usize;
    app(|a| {
        a.video.selected = BTreeSet::from([next]);
        a.video.anchor = next;
        // Keep the card in view.
        let r = card_rect(area, next, a.video.scroll, a.scale);
        if r.top < area.top {
            a.video.scroll -= area.top - r.top;
        } else if r.bottom > area.bottom {
            a.video.scroll += r.bottom - area.bottom;
        }
    });
    crate::selection_changed();
}

/// The selection after clicking card `i` with Ctrl or Shift held or not.
pub fn pick(current: &BTreeSet<usize>, anchor: usize, i: usize, ctrl: bool, shift: bool) -> BTreeSet<usize> {
    if shift {
        let range = anchor.min(i)..=anchor.max(i);
        return if ctrl { current.iter().copied().chain(range).collect() } else { range.collect() };
    }
    if ctrl {
        let mut next = current.clone();
        if !next.remove(&i) {
            next.insert(i);
        }
        return next;
    }
    BTreeSet::from([i])
}

/// (path, bytes) of everything selected.
fn chosen_all() -> Vec<(PathBuf, u64)> {
    app(|a| {
        a.video
            .selected
            .iter()
            .filter_map(|&i| a.video.clips.get(i))
            .map(|c| (c.path.clone(), c.bytes))
            .collect()
    })
}

/// A clip's length, 0 if it cannot be read. From the file: its card may be from before it changed.
fn length_of(path: &Path) -> f64 {
    media::startup().and_then(|()| media::duration(path)).unwrap_or(0.0)
}

/// The selected file, when exactly one is.
fn selected() -> Option<(PathBuf, u64)> {
    let mut all = chosen_all();
    (all.len() == 1).then(|| all.remove(0))
}

/// How many files are selected (0 while a worker is busy with them).
pub fn selection_count() -> usize {
    app(|a| if a.video.busy.is_some() { 0 } else { a.video.selected.len() })
}

pub fn select_all() {
    app(|a| a.video.selected = (0..a.video.clips.len()).collect());
    crate::selection_changed();
    crate::repaint();
}

pub fn select_none() {
    app(|a| a.video.selected.clear());
    crate::selection_changed();
    crate::repaint();
}

/// Open the one selected screenshot in the editor, or play the one selected clip.
pub fn open_selected() {
    let Some((path, ..)) = selected() else { return };
    if app(|a| a.video.gallery) {
        crate::edit_screenshot(&path);
    } else {
        open_trim();
    }
}

/// Ask for a new name with the standard save window, then rename in place.
pub fn rename() {
    let Some((path, ..)) = selected() else { return };
    let current: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    let mut file = [0u16; 1024];
    if current.len() >= file.len() {
        return;
    }
    file[..current.len()].copy_from_slice(&current);
    let gallery = app(|a| a.video.gallery);
    let filter = wide(if gallery { "Images\0*.png;*.jpg;*.jpeg;*.gif\0" } else { "MP4 video\0*.mp4\0" });
    let title = wide(if gallery { "Rename screenshot" } else { "Rename clip" });
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = window();
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_NOCHANGEDIR;
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(0);
    let mut new = PathBuf::from(String::from_utf16_lossy(&file[..len]));
    // A name typed without an extension keeps the file's own.
    if new.extension().is_none() && let Some(ext) = path.extension() {
        new.as_mut_os_string().push(".");
        new.as_mut_os_string().push(ext);
    }
    if new != path {
        match library::rename(&path, &new) {
            Ok(()) => app(|a| a.video.selected.clear()),
            Err(e) => {
                crate::message(&format!("Could not rename: {e}"), MB_ICONWARNING);
            }
        }
        refresh();
        crate::redraw_all();
    }
}

/// Put the files themselves on the clipboard, ready to paste into Discord or a folder.
pub fn copy_file() {
    copy_files(chosen_all().into_iter().map(|c| c.0).collect());
}

fn copy_files(files: Vec<PathBuf>) -> bool {
    if files.is_empty() {
        return false;
    }
    let mut list: Vec<u16> = Vec::new();
    for path in &files {
        list.extend(path.to_string_lossy().encode_utf16().chain([0]));
    }
    list.push(0);
    let header = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, pt: POINT { x: 0, y: 0 }, fNC: 0, fWide: 1 };
    let ok = unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of::<DROPFILES>() + list.len() * 2);
        let data = GlobalLock(memory).cast::<u8>();
        !data.is_null() && {
            std::ptr::write_unaligned(data.cast(), header);
            std::ptr::copy_nonoverlapping(list.as_ptr().cast(), data.add(size_of::<DROPFILES>()), list.len() * 2);
            GlobalUnlock(memory);
            set_clipboard(15, memory) // CF_HDROP
        }
    };
    if !ok {
        crate::message("Could not copy the files. Try again.", MB_ICONWARNING);
    }
    ok
}

fn set_clipboard(format: u32, memory: HANDLE) -> bool {
    unsafe {
        if OpenClipboard(window()) == 0 {
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(format, memory).is_null();
        CloseClipboard();
        ok
    }
}

fn copy_text(text: &str) -> bool {
    let text = wide(text);
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
        let data = GlobalLock(memory).cast::<u16>();
        !data.is_null() && {
            std::ptr::copy_nonoverlapping(text.as_ptr(), data, text.len());
            GlobalUnlock(memory);
            set_clipboard(13, memory) // CF_UNICODETEXT
        }
    }
}

/// Move everything selected to the Recycle Bin, after asking.
pub fn delete() {
    let chosen = chosen_all();
    let question = match chosen.as_slice() {
        [] => return,
        [(one, ..)] => format!("Move {} to the Recycle Bin?", one.file_name().unwrap_or_default().to_string_lossy()),
        many => format!("Move {} files to the Recycle Bin?", many.len()),
    };
    if crate::message(&question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    let failed = chosen.iter().filter(|(path, ..)| !library::recycle(path)).count();
    if failed > 0 {
        crate::message(&format!("{failed} could not be deleted. They may be open in another program."), MB_ICONWARNING);
    }
    app(|a| a.video.selected.clear());
    refresh();
    crate::redraw_all();
}

fn back_up(paths: Vec<PathBuf>) {
    background(move || {
        let result = paths.iter().try_for_each(|p| library::back_up(p));
        Message::BackedUp(result.map_err(|e| e.to_string()))
    });
}

/// Star everything selected; if all are starred already, unstar them.
/// Starred files are never auto-cleaned and are copied to the backup folder.
pub fn star() {
    let chosen = chosen_all();
    let stars = library::stars();
    let starred = |p: &Path| p.file_name().is_some_and(|n| stars.contains(n.to_string_lossy().as_ref()));
    let unstar = chosen.iter().all(|(p, ..)| starred(p));
    let flip: Vec<PathBuf> = chosen.into_iter().map(|c| c.0).filter(|p| starred(p) == unstar).collect();
    flip.iter().for_each(|p| {
        library::toggle_star(p);
    });
    if !unstar && !flip.is_empty() {
        back_up(flip);
    }
    refresh();
    crate::redraw_all();
}

/// After a new video: warn about, or clean up past, the storage limit.
fn enforce_limit() {
    refresh();
    let (limit, autoclean, warned) =
        app(|a| (a.settings.limit_gb as u64 * 1_000_000_000, a.settings.autoclean, a.video.warned));
    // The folder itself, not the page: that can show screenshots, one game, or another order.
    let all = files(&library::videos(), &["mp4"]);
    let clips: Vec<(bool, u64)> = all.iter().map(|(_, c)| (c.starred, c.bytes)).collect();
    if clips.iter().map(|c| c.1).sum::<u64>() <= limit {
        return;
    }
    if autoclean {
        for i in library::over_limit(&clips, limit) {
            library::recycle(&all[i].1.path);
        }
        refresh();
    } else if !warned {
        app(|a| a.video.warned = true);
        tray::notify(window(), "Your videos are over the storage limit. Delete some, or turn on auto-clean under More.");
    }
}

// ---------------------------------------------------------------- shrink, trim, upload

fn export(
    label: &'static str, input: PathBuf, tag: &str, ranges: Vec<(f64, f64)>, target: media::Target,
    captions: Vec<(String, f64, f64, usize)>, sound: bool,
) {
    let mut name = input.file_stem().unwrap_or_default().to_os_string();
    name.push(format!("_{tag}.mp4"));
    let out = input.with_file_name(name);
    if out.exists() {
        let text = format!("{} already exists. Replace it?", out.file_name().unwrap_or_default().to_string_lossy());
        if crate::message(&text, MB_YESNO | MB_ICONQUESTION) != IDYES {
            return next_job(); // the rest of a batch goes on
        }
    }
    app(|a| a.video.busy = Some(label));
    crate::redraw_all();
    background(move || {
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let result = media::startup()
            .and_then(|()| {
                if captions.is_empty() {
                    media::export_ranges(&input, &out, &ranges, target, sound)
                } else {
                    media::export_captions(&input, &out, &ranges, &captions, sound)
                }
            })
            .map_err(|e| e.message())
            .and_then(|()| {
                let pointless = matches!(target, media::Target::Quality(..) | media::Target::Hevc(_));
                if pointless && size(&out) >= size(&input) {
                    Err("this clip is already as small as that level makes it".into())
                } else {
                    Ok(out.clone())
                }
            });
        if result.is_err() {
            let _ = std::fs::remove_file(&out);
        }
        Message::Exported(result)
    });
}

/// `level`: 0 fits Discord, 1 looks the same, 2 is small, 3 is HEVC. Several files go in turn.
pub fn compress(level: usize) {
    let chosen = chosen_all();
    let jobs: VecDeque<_> = chosen
        .into_iter()
        .filter(|&(_, bytes)| level != 0 || bytes > DISCORD_BYTES)
        .map(|(path, _)| (path, level))
        .collect();
    if jobs.is_empty() {
        if level == 0 {
            crate::message("Already within Discord's 20 MB limit.", MB_ICONINFORMATION);
        }
        return;
    }
    app(|a| a.video.queue = jobs);
    next_job();
}

fn skipped_text(names: &[String]) -> String {
    let more = if names.len() > 5 { format!("\nand {} more", names.len() - 5) } else { String::new() };
    format!("Not compressed, because the file could not be read:\n{}{more}", names[..names.len().min(5)].join("\n"))
}

fn next_job() {
    let (path, level, seconds) = loop {
        let Some((path, level)) = app(|a| a.video.queue.pop_front()) else {
            // Told once, at the end, so a batch does not stop to wait for an answer.
            let skipped = app(|a| std::mem::take(&mut a.video.skipped));
            if !skipped.is_empty() {
                crate::redraw_all();
                crate::message(&skipped_text(&skipped), MB_ICONWARNING);
            }
            return;
        };
        let seconds = length_of(&path);
        if seconds > 0.0 {
            break (path, level, seconds);
        }
        app(|a| a.video.skipped.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned()));
    };
    let (tag, target) = [
        ("20MB", media::Target::Fit(DISCORD_BYTES)),
        ("compressed", media::Target::Quality(67, 4320)),
        ("small", media::Target::Quality(46, 720)),
        ("hevc", media::Target::Hevc(60)),
    ][level.min(3)];
    export("Compressing...", path, tag, vec![(0.0, seconds)], target, Vec::new(), true);
}

/// Where the video plays: as large as fits above the timeline, in the video's own shape.
pub fn screen_rect(area: RECT, dpi: i32, size: (u32, u32), fullscreen: bool) -> RECT {
    let px = |v: i32| v * dpi / 96;
    let room = if fullscreen {
        ((area.right - area.left).max(px(40)), (area.bottom - area.top).max(px(40)))
    } else {
        let strip = timeline_rect(area, dpi);
        ((area.right - area.left - px(40)).max(px(40)), (strip.top - area.top - px(32)).max(px(40)))
    };
    let (w, h) = media::fit(size, room);
    let left = (area.left + area.right - w) / 2;
    let top = area.top + (room.1 - h) / 2 + if fullscreen { 0 } else { px(14) };
    RECT { left, top, right: left + w, bottom: top + h }
}

fn content_area() -> RECT {
    let main = window();
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(main, &mut client) };
    app(|a| crate::canvas::area(client, a))
}

/// Run `f` on the player without holding the app state (it can send window messages).
fn with_player(f: impl FnOnce(&mut Player)) {
    if let Some(mut player) = app(|a| a.video.trim.as_mut().and_then(|t| t.player.take())) {
        f(&mut player);
        app(|a| {
            if let Some(t) = &mut a.video.trim {
                t.player = Some(player);
            }
        });
    }
}

/// Keep the video surface in step with the window size.
pub fn place_player() {
    let area = content_area();
    let r = app(|a| a.video.trim.as_ref().map(|t| screen_rect(area, a.scale, t.size, a.fullscreen)));
    if let Some(r) = r {
        with_player(|p| p.place(r));
    }
}

/// The player view: watch the clip and choose what to keep.
pub fn open_trim() {
    let Some((path, _)) = selected() else { return };
    let length = length_of(&path);
    if length <= 0.0 {
        crate::message("Could not play this clip: the file could not be read. It may be damaged or still recording.", MB_ICONWARNING);
        return;
    }
    let area = content_area();
    let shape = media::startup().and_then(|()| media::size(&path)).unwrap_or((16, 9));
    let fps = media::startup().and_then(|()| media::rate(&path)).unwrap_or(30.0);
    let r = app(|a| screen_rect(area, a.scale, shape, a.fullscreen));
    let player = match Player::open(window(), &path, r) {
        Ok(p) => p,
        Err(e) => {
            crate::message(&format!("Could not play this clip: {}", e.message()), MB_ICONWARNING);
            return;
        }
    };
    let (volume, muted) = app(|a| (a.volume, a.muted));
    player.volume(volume);
    player.mute(muted);
    // Outside the app() borrow: opening the file is a COM call that can dispatch messages.
    let sound = media::has_audio(&path);
    app(|a| {
        a.video.trim = Some(Trim {
            path: path.clone(), length, from: 0.0, to: length,
            frames: Vec::new(), player: Some(player), at: 0.0, drag: None, trimming: false, size: shape, fps, cuts: Vec::new(), captions: Vec::new(),
            sound,
        })
    });
    background(move || {
        let _ = media::startup();
        let frames = (0..8)
            .filter_map(|i| media::thumbnail(&path, length * (i as f64 + 0.5) / 8.0, 128, 72).ok())
            .collect();
        Message::TrimFrames(frames)
    });
    unsafe { SetTimer(window(), PLAY_TIMER, 100, None) };
    with_player(Player::play);
    crate::layout();
    // The player was sized on the Video page; the player pages have no rails.
    place_player();
    crate::redraw_all();
}

/// Show the handles and the trim buttons. There is no way back but to close the player.
pub fn start_trim() {
    app(|a| {
        if let Some(t) = &mut a.video.trim {
            t.trimming = true;
        }
    });
    crate::layout();
    place_player();
    crate::redraw_all();
}

/// The mouse let go of the playhead: a clip that was playing goes on from there.
fn end_scrub() {
    with_player(|p| {
        if p.playing {
            p.play();
        }
    });
}

pub fn play_pause() {
    // Space during a drag would run the clip under the seeks.
    if app(|a| a.video.trim.as_ref().is_some_and(|t| t.drag.is_some())) && unsafe { GetCapture() } == window() {
        return;
    }
    let restart = app(|a| a.video.trim.as_ref().filter(|t| t.at >= t.to - 0.15).map(|t| t.from));
    with_player(|p| {
        if p.playing {
            p.pause();
        } else {
            if let Some(from) = restart {
                p.seek(from);
            }
            p.play();
        }
    });
    crate::redraw_all();
}

/// Nobody is watching: the window was closed to the tray, minimized or hidden for a snip.
pub fn pause() {
    let mut paused = false;
    with_player(|p| {
        paused = p.playing;
        if paused {
            p.pause();
        }
    });
    if paused {
        crate::redraw_button(crate::PLAY_PAUSE);
    }
}

/// The steps the volume button goes through.
const VOLUME_STEPS: [u32; 5] = [0, 25, 50, 75, 100];

/// The next value in a cycle; an unknown value starts the cycle over.
fn cycled<T: PartialEq + Copy>(steps: &[T], now: T) -> T {
    let at = steps.iter().position(|s| *s == now).map_or(0, |i| (i + 1) % steps.len());
    steps[at]
}

pub fn cycle_volume() {
    let volume = app(|a| {
        a.volume = cycled(&VOLUME_STEPS, a.volume);
        a.volume
    });
    with_player(|p| p.volume(volume));
    crate::redraw_button(crate::VOLUME);
}

pub fn toggle_player_mute() {
    let muted = app(|a| {
        a.muted = !a.muted;
        a.muted
    });
    with_player(|p| p.mute(muted));
    crate::redraw_button(crate::MUTE);
}

pub fn step_frame() {
    let step = app(|a| a.video.trim.as_ref().map_or(1.0 / 30.0, |t| 1.0 / t.fps.max(1.0)));
    with_player(|p| p.step(step));
    crate::redraw_all();
}

pub fn play_label() -> String {
    let playing = app(|a| a.video.trim.as_ref().is_some_and(|t| t.player.as_ref().is_some_and(|p| p.playing)));
    if playing { "Pause".into() } else { "Play".into() }
}

/// Move the playhead, and stop at the end of the kept part.
pub fn tick() {
    // The mouse owns the playhead while it scrubs. A lost capture ends that.
    if app(|a| a.video.trim.as_ref().is_some_and(|t| t.drag == Some(Grip::Head))) {
        if unsafe { GetCapture() } == window() {
            return;
        }
        app(|a| a.video.trim.as_mut().map(|t| t.drag = None));
        end_scrub();
    }
    let Some((end, cuts)) = app(|a| a.video.trim.as_ref().map(|t| (t.to, t.cuts.clone()))) else { return };
    let mut stopped = false;
    let mut at = None;
    with_player(|p| {
        at = p.position();
        // Playing the result: jump over what is cut out.
        if p.playing
            && let Some(&(_, skip)) = at.and_then(|t| cuts.iter().find(|c| c.0 <= t && t < c.1))
        {
            p.seek(skip);
            at = Some(skip);
        }
        if p.playing && at.is_some_and(|t| t >= end - 0.05) {
            p.pause();
            stopped = true;
        }
    });
    let moved = app(|a| match (&mut a.video.trim, at) {
        (Some(t), Some(at)) if (t.at - at).abs() > 0.02 => {
            t.at = at;
            true
        }
        _ => false,
    });
    if stopped {
        crate::redraw_all();
    }
    if moved {
        let area = content_area();
        let mut strip = app(|a| timeline_rect(area, a.scale));
        (strip.left, strip.right) = (area.left, area.right);
        strip.top -= 16;
        strip.bottom = area.bottom;
        unsafe { InvalidateRect(window(), &strip, 0) };
    }
}

pub fn close_trim() {
    unsafe { KillTimer(window(), PLAY_TIMER) };
    // Taken out first: closing the player sends window messages.
    let gone = app(|a| a.video.trim.take());
    drop(gone);
    crate::layout();
    crate::redraw_all();
}

/// What is left of `from..to` once `cuts` are taken out, in order. Slivers under a tenth of a second go.
pub fn keeps(from: f64, to: f64, cuts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut cuts = cuts.to_vec();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut out, mut at) = (Vec::new(), from);
    for (c0, c1) in cuts {
        if c0 > at {
            out.push((at, c0.min(to)));
        }
        at = at.max(c1);
    }
    if at < to {
        out.push((at, to));
    }
    out.retain(|r| r.1 - r.0 >= 0.1);
    out
}

/// Take what the two handles hold out of the video, and open the handles again.
pub fn cut_out() {
    app(|a| {
        if let Some(t) = &mut a.video.trim {
            // Only the middle of the video can go: cutting all of it would leave nothing.
            if t.to - t.from >= 0.1 && (t.from > 0.0 || t.to < t.length) {
                t.cuts.push((t.from, t.to));
                (t.from, t.to) = (0.0, t.length);
            }
        }
    });
    crate::redraw_all();
}

pub fn undo_cut() {
    app(|a| {
        if let Some(t) = &mut a.video.trim
            && let Some((from, to)) = t.cuts.pop()
        {
            (t.from, t.to) = (from, to);
        }
    });
    crate::redraw_all();
}

/// Add a caption for the kept part, or remove one.
pub fn caption_menu() {
    let Some((from, to)) = app(|a| a.video.trim.as_ref().map(|t| (t.from, t.to))) else {
        return;
    };
    let all = app(|a| {
        a.video
            .trim
            .as_ref()
            .map(|t| t.captions.iter().map(|c| (c.from, c.to, c.text.chars().take(40).collect::<String>())).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    // The menu reads these in place, so they must outlive it.
    let mut texts = vec![format!("Add a caption for {from:.1} to {to:.1} s...")];
    for (f, t, text) in &all {
        texts.push(format!("Remove {f:.1}-{t:.1} s: {text}"));
    }
    let entries: Vec<crate::Entry> =
        texts.iter().enumerate().map(|(i, text)| crate::item(i as i32 + 1, text, false)).collect();
    match crate::menu(Some(crate::CAPTION), &entries) {
        1 => {
            let Some(text) = crate::input::ask_text("Caption", "The words to show on the clip.", "") else { return };
            if text.trim().is_empty() {
                return;
            }
            let places = ["Top", "Middle", "Bottom"].map(str::to_string);
            let position = crate::choose(crate::CAPTION, &places, 2).unwrap_or(2);
            app(|a| {
                if let Some(t) = &mut a.video.trim {
                    t.captions.push(Caption { text: text.trim().to_string(), from, to, position });
                }
            });
            crate::redraw_all();
        }
        n if n >= 2 => {
            app(|a| {
                if let Some(t) = &mut a.video.trim {
                    let i = (n - 2) as usize;
                    if i < t.captions.len() {
                        t.captions.remove(i);
                    }
                }
            });
            crate::redraw_all();
        }
        _ => {}
    }
}

pub fn save_trim() {
    let Some((path, ranges, captions, sound)) = app(|a| {
        a.video.trim.as_ref().map(|t| {
            (
                t.path.clone(),
                keeps(t.from, t.to, &t.cuts),
                t.captions.iter().map(|c| (c.text.clone(), c.from, c.to, c.position)).collect(),
                t.sound,
            )
        })
    }) else {
        return;
    };
    if ranges.is_empty() {
        crate::message("Nothing is left to save.", MB_ICONINFORMATION);
        return;
    }
    close_trim();
    export("Trimming...", path, "trimmed", ranges, media::Target::Same, captions, sound);
}

/// Keep or drop the sound of the file that Save trimmed writes.
pub fn toggle_trim_sound() {
    app(|a| {
        if let Some(t) = &mut a.video.trim {
            t.sound = !t.sound;
        }
    });
    crate::redraw_button(crate::TRIM_SOUND);
}

/// Remove the sound from the selected clips, as copies or over the originals.
pub fn mute_clip() {
    let chosen = chosen_all();
    if chosen.is_empty() {
        return;
    }
    let entries = [
        crate::item(1, "Save copies without sound", false),
        crate::item(2, "Replace them without sound", false),
    ];
    let replace = match crate::menu(Some(crate::MUTE_CLIP), &entries) {
        1 => false,
        2 => true,
        _ => return,
    };
    if replace
        && crate::message(
            "Replace the selected clips without sound? The originals are overwritten.",
            MB_YESNO | MB_ICONWARNING,
        ) != IDYES
    {
        return;
    }
    app(|a| a.video.busy = Some(if replace { "Removing the sound..." } else { "Saving muted copies..." }));
    crate::redraw_all();
    background(move || {
        let result = (|| -> Result<PathBuf, String> {
            media::startup().map_err(|e| e.message())?;
            let mut last = None;
            for (path, ..) in &chosen {
                if replace {
                    let temp = path.with_extension("mute.mp4");
                    if let Err(e) = media::strip_audio(path, &temp) {
                        let _ = std::fs::remove_file(&temp);
                        return Err(e.message());
                    }
                    if let Err(e) = std::fs::rename(&temp, path) {
                        let _ = std::fs::remove_file(&temp);
                        return Err(e.to_string());
                    }
                    last = Some(path.clone());
                } else {
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    let mut out = path.with_file_name(format!("{stem}_muted.mp4"));
                    let mut n = 2;
                    while out.exists() {
                        out = path.with_file_name(format!("{stem}_muted{n}.mp4"));
                        n += 1;
                    }
                    if let Err(e) = media::strip_audio(path, &out) {
                        let _ = std::fs::remove_file(&out);
                        return Err(e.message());
                    }
                    last = Some(out);
                }
            }
            last.ok_or_else(|| "Nothing was selected.".to_string())
        })();
        Message::Exported(result)
    });
}

/// Make a GIF of the kept part, with the width and speed picked from menus.
pub fn export_gif() {
    let Some((path, from, to)) = app(|a| a.video.trim.as_ref().map(|t| (t.path.clone(), t.from, t.to))) else { return };
    if to - from < 0.1 {
        crate::message("The kept part is too short for a GIF.", MB_ICONINFORMATION);
        return;
    }
    let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let Some(w) = crate::choose(crate::GIF, &list(&["360 px", "480 px", "720 px", "The clip's own width"]), 1) else { return };
    let Some(f) = crate::choose(crate::GIF, &list(&["10 pictures a second", "15 pictures a second", "20 pictures a second", "30 pictures a second"]), 1) else { return };
    let (width, fps) = ([360, 480, 720, 0][w], [10, 15, 20, 30][f]);
    if ((to - from) * fps as f64) as usize > MAX_GIF_FRAMES {
        let text = format!("Only the first {} pictures are kept, about {:.0} seconds. Make a shorter GIF?", MAX_GIF_FRAMES, MAX_GIF_FRAMES as f64 / fps as f64);
        if crate::message(&text, MB_YESNO | MB_ICONQUESTION) != IDYES {
            return;
        }
    }
    let out = path.with_extension("gif");
    if out.exists() {
        let text = format!("{} already exists. Replace it?", out.file_name().unwrap_or_default().to_string_lossy());
        if crate::message(&text, MB_YESNO | MB_ICONQUESTION) != IDYES {
            return;
        }
    }
    app(|a| a.video.busy = Some("Making the GIF..."));
    crate::redraw_all();
    background(move || Message::Exported(make_gif(&path, from, to, width, fps, &out).map(|()| out)));
}

fn make_gif(path: &Path, from: f64, to: f64, width: u32, fps: u32, out: &Path) -> Result<(), String> {
    let fail = |e: windows::core::Error| e.message().to_string();
    let _ = media::startup();
    let size = media::size(path).map_err(fail)?;
    let w = (if width == 0 { size.0 } else { width.min(size.0) }).max(2) & !1;
    let h = ((size.1 as f64 * w as f64 / size.0 as f64) as u32).max(2) & !1;
    let total = (((to - from) * fps as f64).ceil() as usize).clamp(1, MAX_GIF_FRAMES);
    // Under another name until it is whole, so a failure leaves the old GIF alone.
    let part = out.with_extension("gif.part");
    // Half of the processor, behind everything else that runs.
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 8);
    let (jobs, todo) = std::sync::mpsc::sync_channel::<(usize, Vec<u8>, u16)>(workers);
    let todo = Mutex::new(todo);
    let result = std::thread::scope(|scope| {
        let jobs = jobs; // dropped at the end of this block, which ends the workers
        let file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut gif = crate::gif::Gif::new(std::io::BufWriter::new(file), w, h).map_err(|e| e.to_string())?;
        let (done, blocks) = std::sync::mpsc::channel();
        for _ in 0..workers {
            let (done, todo, shape) = (done.clone(), &todo, gif.shape());
            scope.spawn(move || {
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                loop {
                    let job = todo.lock().unwrap().recv();
                    let Ok((n, bgra, delay)) = job else { return };
                    if done.send((n, shape.encode(&bgra, delay))).is_err() {
                        return;
                    }
                }
            });
        }
        drop(done);
        let (mut early, mut written) = (HashMap::new(), 0); // blocks done before their turn
        let mut store = |(n, block): (usize, Vec<u8>)| {
            early.insert(n, block);
            while let Some(block) = early.remove(&written) {
                gif.add(&block)?;
                written += 1;
            }
            std::io::Result::Ok(())
        };
        let mut shown = Vec::new(); // the picture on screen
        let (mut count, mut sent, mut failed) = (0, 0, None);
        // Show the current picture until tick `until` of the GIF's clock, however long that is:
        // recordings skip frames while the screen is still.
        let mut show = |shown: &[u8], until: usize| {
            if until > count && !shown.is_empty() {
                let mut bgra = Vec::new();
                record::nv12_to_bgra(shown, size, (w, h), &mut bgra);
                let _ = jobs.send((sent, bgra, crate::gif::delay(count, until, fps)));
                (count, sent) = (until, sent + 1);
                failed = failed.take().or(blocks.try_iter().try_for_each(&mut store).err());
            }
            count < total && failed.is_none()
        };
        let mut more = true;
        let decoded = media::decode_from(path, from, size.0, size.1, |time, nv12| {
            let ticks = (time as f64 / 10_000_000.0 - 0.001 - from) * fps as f64;
            more = show(&shown, (ticks.ceil().max(0.0) as usize).min(total));
            shown.clear();
            shown.extend_from_slice(nv12);
            // The error only ends the reading early.
            if more { Ok(()) } else { Err(windows::core::Error::empty()) }
        });
        if more {
            decoded.map_err(fail)?;
            show(&shown, total);
        }
        if let Some(e) = failed {
            return Err(e.to_string());
        }
        if count == 0 {
            return Err("No pictures in that part.".into());
        }
        drop(jobs);
        blocks.iter().try_for_each(&mut store).map_err(|e| e.to_string())?;
        gif.finish().map_err(|e| e.to_string())?;
        std::fs::rename(&part, out).map_err(|e| e.to_string())
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Join the selected clips into one file, oldest first, without re-encoding.
pub fn merge() {
    if app(|a| a.video.gallery) {
        return;
    }
    let chosen = chosen_all();
    if chosen.len() < 2 {
        crate::message("Select at least two clips to merge.", MB_ICONINFORMATION);
        return;
    }
    // The list is newest first; a joined clip reads in the order it was played.
    let mut files: Vec<PathBuf> = chosen.into_iter().map(|c| c.0).collect();
    files.reverse();
    let game = files[0]
        .file_stem()
        .map(|s| library::split_name(&s.to_string_lossy()).0.unwrap_or("").to_string())
        .unwrap_or_default();
    let out = library::videos().join(media::file_name(&game, "Merged"));
    app(|a| a.video.busy = Some("Merging..."));
    crate::redraw_all();
    background(move || Message::Exported(media::merge(&files, &out).map(|()| out)));
}

/// `host` 0 is Catbox (kept), 1 is Litterbox (3 days), 2 is Pixeldrain, 3 is Discord.
/// Every selected file is uploaded and the links are collected in one reply.
pub fn upload(host: usize) {
    let chosen = chosen_all();
    if chosen.is_empty() {
        return;
    }
    let (name, limit, warning) = match host {
        0 => ("Catbox", 200_000_000u64, "Links stay online, and an upload without an account cannot be deleted."),
        1 => ("Litterbox", 1_000_000_000, "Links are deleted after 3 days."),
        2 => ("Pixeldrain", 20_000_000_000, "The links are public while the files are kept."),
        _ => ("Discord", 0, "The files go to your Discord server."),
    };
    if host == 3 && library::discord_webhook().is_none() {
        crate::message("Set your Discord webhook first: More > Upload services.", MB_ICONINFORMATION);
        return;
    }
    let files: Vec<PathBuf> = chosen.iter().filter(|c| limit == 0 || c.1 <= limit).map(|c| c.0.clone()).collect();
    if files.is_empty() {
        crate::message(&format!("{name} takes files up to {} MB. Trim or shrink them first.", limit / 1_000_000), MB_ICONINFORMATION);
        return;
    }
    let question = format!(
        "Upload {} {} to {name}?\n\nAnyone with the link can watch {}. {warning}",
        files.len(),
        if files.len() == 1 { "file" } else { "files" },
        if files.len() == 1 { "it" } else { "them" },
    );
    if crate::message(&question, MB_YESNO | MB_ICONWARNING) != IDYES {
        return;
    }
    send_upload(host, files);
}

/// Upload these files to `host`, one after the other, and report them together.
fn send_upload(host: usize, files: Vec<PathBuf>) {
    app(|a| a.video.busy = Some("Uploading..."));
    crate::redraw_all();
    background(move || {
        let results = files
            .into_iter()
            .map(|path| {
                let link = match host {
                    0 => run_curl("https://catbox.moe/user/api.php", None, &path),
                    1 => run_curl("https://litterbox.catbox.moe/resources/internals/api.php", Some("72h"), &path),
                    2 => upload_pixeldrain(&path),
                    _ => upload_discord(&path),
                };
                (path, link)
            })
            .collect();
        Message::Uploaded(host, results)
    });
}

/// POST a file to `address` as form field `field` and return the reply body.
fn curl_upload(address: &str, field: &str, path: &Path) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut curl = std::process::Command::new(format!(r"{system}\System32\curl.exe"));
    curl.creation_flags(NO_WINDOW).args(["--silent", "--show-error", "--fail", "--max-time", "900", "--config", "-"]);
    curl.arg("-F").arg(format!("{field}=@\"{}\"", path.display()));
    // A webhook address is a password, and any program can read another's command line.
    let safe: String = address.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '\\')).collect();
    use std::process::Stdio;
    let mut curl = curl.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    if let Some(mut input) = curl.stdin.take() {
        use std::io::Write;
        input.write_all(format!("url = \"{safe}\"\n").as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = curl.wait_with_output().map_err(|e| e.to_string())?;
    let body = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(body)
    } else {
        let error = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if error.is_empty() { body } else { error })
    }
}

fn upload_pixeldrain(path: &Path) -> Result<String, String> {
    let body = curl_upload("https://pixeldrain.com/api/file", "file", path)?;
    let id = library::json_value(&body, "id").ok_or(body)?;
    Ok(format!("https://pixeldrain.com/u/{id}"))
}

/// Without `wait`, Discord answers with nothing, so there is no link.
fn with_wait(hook: &str) -> String {
    format!("{hook}{}wait=true", if hook.contains('?') { '&' } else { '?' })
}

fn discord_error(e: String) -> String {
    if e.contains("returned error: 413") { TOO_BIG.to_string() } else { e }
}

fn upload_discord(path: &Path) -> Result<String, String> {
    let hook = library::discord_webhook().ok_or("No Discord webhook is set.")?;
    let body = curl_upload(&with_wait(&hook), "files[0]", path)
        .map_err(discord_error)?;
    // JSON may write "&" as an escape.
    library::json_value(&body, "url").map(|link| link.replace(r"\u0026", "&")).ok_or_else(|| "Discord accepted it but sent no link.".to_string())
}

/// What to send, in order, until Discord takes one: None is the clip itself, Some a copy of that many bytes.
/// The last is for servers that still have the older 10 MB limit.
fn attempts(size: u64, limit_mb: u64, refused: u64) -> Vec<Option<u64>> {
    let below = refused.min(limit_mb * 1_000_000 + 1);
    let copies = WEBHOOK_LIMITS.iter().rev().map(|l| l.0).chain([10]).map(|mb| mb * 975_000);
    let whole = (size < below).then_some(None);
    whole.into_iter().chain(copies.filter(|&fit| fit < size.min(below)).map(Some)).collect()
}

/// Another webhook or server may take more.
pub fn forget_refusal() {
    REFUSED.store(u64::MAX, Relaxed);
}

/// Keep clips that are not on their way yet from going out.
pub fn stop_sending() {
    SENDING.store(false, Relaxed);
}

/// Send a clip to the webhook, as a smaller copy if it has to be. The clip itself is only read.
fn send_clip(path: &Path, limit_mb: u64) -> Result<(String, u64, u64), String> {
    static TURN: Mutex<()> = Mutex::new(()); // one at a time, however fast the clips come
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let path = &library::current(path); // it may have been renamed while it waited
    let upload = |file: &Path| {
        if SENDING.load(Relaxed) { upload_discord(file) } else { Err("Automatic sending was turned off.".to_string()) }
    };
    let hook = library::discord_webhook();
    let bytes = |p: &Path| std::fs::metadata(p).map(|m| m.len()).map_err(|e| e.to_string());
    let size = bytes(path)?;
    let folder = std::env::temp_dir().join("ScreenRust-send");
    let copy = folder.join(path.file_name().unwrap_or_default()); // Discord shows the name
    let send = |fit: Option<u64>| -> Result<(Result<String, String>, u64), String> {
        let Some(most) = fit else { return Ok((upload(path), size)) };
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        media::startup()
            .and_then(|()| media::export_ranges(path, &copy, &[(0.0, media::duration(path)?)], media::Target::Fit(most), true))
            .map_err(|e| e.message())?;
        Ok((upload(&copy), bytes(&copy)?))
    };
    let mut result = Err(TOO_BIG.to_string());
    for fit in attempts(size, limit_mb, REFUSED.load(Relaxed)) {
        if !SENDING.load(Relaxed) {
            result = Err("Automatic sending was turned off.".to_string());
            break; // before the work of making a copy
        }
        result = send(fit).and_then(|(link, sent)| {
            // A webhook that was changed meanwhile may take more.
            if link.as_ref().is_err_and(|e| e == TOO_BIG) && hook == library::discord_webhook() {
                REFUSED.fetch_min(fit.unwrap_or(size).min(sent), Relaxed);
            }
            Ok((link?, size, sent))
        });
        if !result.as_ref().is_err_and(|e| e == TOO_BIG) {
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&folder);
    result
}

/// Put every link of the batch on the clipboard, and say how that went.
fn copy_links() -> String {
    let text = library::batch_links().join("\n");
    if !copy_text(&text) {
        return "The clipboard is in use by another program. Use More > Uploads and updates > Copy clip links.".into();
    }
    let long = " They are too long for one message without Nitro (2,000 characters). Paste them in parts.";
    format!("All links are on your clipboard.{}", if text.len() > 2000 { long } else { "" })
}

pub fn copy_batch_links() {
    let count = library::batch_links().len();
    let text = if count == 0 {
        "There are no clip links yet. A clip you send to Discord adds its link here.".to_string()
    } else {
        format!(
            "Clip links in this batch: {count}\n{}\n\nPaste them inside Discord. Outside Discord, the links can stop working after about a day.",
            copy_links()
        )
    };
    crate::message(&text, MB_ICONINFORMATION);
}

/// The original clips, to paste from the user's own account: that is where Nitro counts.
pub fn copy_batch_files() {
    let all = library::batch();
    let files: Vec<PathBuf> = all.iter().map(|b| b.0.clone()).filter(|p| p.exists()).collect();
    let (count, missing) = (files.len(), all.len() - files.len());
    if count == 0 {
        crate::message("This batch has no clips on this PC.", MB_ICONINFORMATION);
    } else if copy_files(files) {
        let mut text = format!(
            "Original clips on your clipboard: {count}\n\nPaste them in Discord. They are not compressed, and the limit of your own account counts: 20 MB for each file without Nitro, 50 MB with Nitro Basic, and more with Nitro."
        );
        if count > 10 {
            text += "\n\nDiscord takes 10 files in one message, so it may not accept all of them at once.";
        }
        if missing > 0 {
            text += &format!("\n\nNo longer in their folder, so not copied: {missing}");
        }
        crate::message(&text, MB_ICONINFORMATION);
    }
}

/// Windows ships curl, so uploading needs no extra code.
fn run_curl(address: &str, keep: Option<&str>, path: &Path) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut curl = std::process::Command::new(format!(r"{system}\System32\curl.exe"));
    curl.creation_flags(NO_WINDOW).args(["--silent", "--show-error", "--fail", "--max-time", "900"]);
    curl.args(["-F", "reqtype=fileupload"]);
    if let Some(time) = keep {
        curl.arg("-F").arg(format!("time={time}"));
    }
    curl.arg("-F").arg(format!("fileToUpload=@\"{}\"", path.display())).arg(address);
    let out = curl.output().map_err(|e| e.to_string())?;
    let link = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && link.starts_with("https://") {
        Ok(link)
    } else {
        let error = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if error.is_empty() { link } else { error })
    }
}

// ---------------------------------------------------------------- messages

pub fn handle(message: Message) {
    let main = window();
    match message {
        Message::Recorder(Event::Saved(path)) => {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let game = library::split_name(&name).0.unwrap_or("");
            let (dpi, beep) = app(|a| (a.scale, a.settings.clip_sound));
            let kind = if name.contains("Recording_") { "Recording" } else { "Clip" };
            popup::show(unsafe { GetForegroundWindow() }, &format!("{kind} saved  {game}"), dpi);
            if beep {
                popup::play_sound();
            }
            if kind == "Clip" {
                let (on, limit) = app(|a| {
                    a.video.last_clip = Some(std::time::SystemTime::now());
                    (a.settings.auto_send, WEBHOOK_LIMITS[a.settings.webhook_limit].0)
                });
                if on {
                    SENDING.store(true, Relaxed);
                    let path = path.clone();
                    background(move || {
                        let result = send_clip(&path, limit);
                        Message::Sent(path, result)
                    });
                }
            }
            enforce_limit();
        }
        Message::Recorder(Event::Warning(text)) => {
            crate::message(&text, MB_ICONWARNING);
        }
        Message::Recorder(Event::Silent(what)) => {
            let dpi = app(|a| a.scale);
            popup::show(unsafe { GetForegroundWindow() }, &format!("No {what}. Trying again."), dpi);
        }
        Message::Recorder(Event::Failed(text)) => {
            // A dead recorder means the switches must not claim it is still on.
            let dead = app(|a| !a.video.recorder.as_ref().is_some_and(Recorder::alive));
            if dead || text.starts_with("Recording stopped") {
                app(|a| {
                    a.video.recording = None;
                    a.settings.replay = false;
                });
                unsafe { KillTimer(main, RECORD_TIMER) };
                shutdown();
                app(|a| a.video.running = None);
                crate::redraw_all();
            }
            crate::message(&text, MB_ICONWARNING);
        }
        Message::Thumbnail(path, image, seconds) => {
            app(|a| {
                // Without an entry the list was read again since: let the card ask again.
                if image.is_some() || a.video.thumbs.contains_key(&path) {
                    a.video.thumbs.insert(path, (image, seconds));
                }
            })
        }
        Message::Exported(result) => {
            app(|a| a.video.busy = None);
            match result {
                Ok(_) => enforce_limit(),
                Err(e) => {
                    // A batch can fail halfway, after some files changed on disk.
                    refresh();
                    crate::message(&format!("That did not work: {e}"), MB_ICONERROR);
                }
            }
            next_job();
            crate::redraw_all();
        }
        Message::Uploaded(host, results) => {
            app(|a| a.video.busy = None);
            crate::redraw_all();
            let links: Vec<String> = results.iter().filter_map(|(_, r)| r.as_ref().ok().cloned()).collect();
            let copied = if links.is_empty() {
                String::new()
            } else if host == 3 {
                results.iter().for_each(|(path, r)| library::add_to_batch(path, r.as_deref().unwrap_or("")));
                if app(|a| a.settings.batch_clip) {
                    copy_links()
                } else {
                    "The links are saved: More > Uploads and updates > Copy clip links.".into()
                }
            } else if copy_text(&links.join("\n")) {
                "The links are on your clipboard.".into()
            } else {
                String::new()
            };
            let lines: Vec<String> = results
                .iter()
                .map(|(path, r)| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    match r {
                        Ok(link) => format!("{name}: {link}"),
                        Err(e) => format!("{name} failed: {e}"),
                    }
                })
                .collect();
            let icon = if links.is_empty() { MB_ICONERROR } else { MB_ICONINFORMATION };
            crate::message(&format!("{}\n{copied}", lines.join("\n")), icon);
            // Only what failed goes again.
            let failed: Vec<PathBuf> = results.iter().filter(|(_, r)| r.is_err()).map(|(p, _)| p.clone()).collect();
            if !failed.is_empty()
                && crate::message(&format!("{} upload(s) failed. Try them again?", failed.len()), MB_YESNO | MB_ICONWARNING) == IDYES
            {
                send_upload(host, failed);
            }
        }
        // Only notifications: a dialog would take the game's place on the screen.
        Message::Sent(path, result) => {
            library::add_to_batch(&path, result.as_ref().map_or("", |r| &r.0));
            let text = match result {
                Ok((_, before, after)) => {
                    let mut text = format!("Clip sent to Discord. Links saved: {}.", library::batch_links().len());
                    if after < before {
                        let mb = |bytes: u64| bytes as f64 / 1e6;
                        text += &format!(" Compressed from {:.0} MB to {:.0} MB.", mb(before), mb(after));
                    }
                    if app(|a| a.settings.batch_clip) {
                        text += " ";
                        text += &copy_links();
                    }
                    text
                }
                Err(e) => format!("Clip not sent to Discord. It is still in your library, so you can upload it by hand. {e}"),
            };
            tray::notify(main, &text);
        }
        Message::BackedUp(result) => {
            if let Err(e) = result {
                crate::message(&format!("The backup copy failed: {e}"), MB_ICONWARNING);
            }
        }
        Message::TrimFrames(frames) => app(|a| {
            if let Some(t) = &mut a.video.trim {
                t.frames = frames;
            }
        }),
    }
    crate::repaint();
}

// ---------------------------------------------------------------- drawing and mouse

/// How many cards fit in a row.
pub fn columns(area: RECT, dpi: i32) -> usize {
    let px = |v: i32| v * dpi / 96;
    let gap = px(16);
    ((area.right - area.left - gap) / (px(CARD.0) + gap)).max(1) as usize
}

/// Card `i` in a grid filling `area`.
pub fn card_rect(area: RECT, i: usize, scroll: i32, dpi: i32) -> RECT {
    let px = |v: i32| v * dpi / 96;
    let gap = px(16);
    let columns = columns(area, dpi);
    let left = area.left + gap + (i % columns) as i32 * (px(CARD.0) + gap);
    let top = area.top + gap + (i / columns) as i32 * (px(CARD.1) + gap) - scroll;
    RECT { left, top, right: left + px(CARD.0), bottom: top + px(CARD.1) }
}

/// The grid's scrollbar: its track, its thumb and the furthest scroll. None when every card fits.
fn scroll_bar(area: RECT, count: usize, scroll: i32, dpi: i32) -> Option<(RECT, RECT, i32)> {
    let px = |v: i32| v * dpi / 96;
    // The status line covers the bottom of the grid.
    let bottom = area.bottom - px(28);
    let max = card_rect(area, count.checked_sub(1)?, 0, dpi).bottom + px(16) - bottom;
    // The gap right of the last column is 16, so the track never covers a card.
    let track = RECT { left: area.right - px(14), top: area.top + px(4), right: area.right, bottom: bottom - px(4) };
    let (view, tall) = (bottom - area.top, track.bottom - track.top);
    if max <= 0 || tall <= px(32) {
        return None;
    }
    let size = ((tall as i64 * view as i64 / (view + max) as i64) as i32).max(px(32));
    let top = track.top + ((tall - size) as i64 * scroll.clamp(0, max) as i64 / max as i64) as i32;
    Some((track, RECT { left: track.right - px(9), top, right: track.right - px(3), bottom: top + size }, max))
}

/// Scroll with the mouse on the scrollbar. Returns false when the message is not for it.
fn drag_scroll(a: &mut App, area: RECT, msg: u32, wp: WPARAM, at: POINT) -> bool {
    if msg == WM_LBUTTONUP {
        return a.video.grab.take().is_some();
    }
    let press = matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK);
    if press {
        a.video.grab = None;
    } else if msg != WM_MOUSEMOVE || wp & 1 == 0 || a.video.grab.is_none() {
        return false;
    }
    let bar = if a.video.trim.is_none() { scroll_bar(area, a.video.clips.len(), a.video.scroll, a.scale) } else { None };
    let Some((track, thumb, max)) = bar else { return false };
    let size = thumb.bottom - thumb.top;
    if press {
        if at.x < track.left || at.y < track.top || at.y >= track.bottom {
            return false;
        }
        // A click beside the thumb brings its middle to the mouse.
        let on = at.y >= thumb.top && at.y < thumb.bottom;
        a.video.grab = Some(if on { at.y - thumb.top } else { size / 2 });
        if on {
            return true;
        }
    }
    let top = at.y - a.video.grab.unwrap_or(0) - track.top;
    let room = (track.bottom - track.top - size).max(1);
    a.video.scroll = (top.clamp(0, room) as i64 * max as i64 / room as i64) as i32;
    true
}

/// The trim timeline strip inside `area`.
pub fn timeline_rect(area: RECT, dpi: i32) -> RECT {
    let px = |v: i32| v * dpi / 96;
    RECT { left: area.left + px(40), top: area.bottom - px(112), right: area.right - px(40), bottom: area.bottom - px(48) }
}

/// Where this time is on the timeline.
fn strip_x(strip: RECT, seconds: f64, length: f64) -> i32 {
    strip.left + (seconds / length * (strip.right - strip.left) as f64) as i32
}

/// What a press at `x` takes hold of: in trim mode the nearer handle within `reach`, else the playhead.
fn grip(x: i32, from: i32, to: i32, reach: i32, trimming: bool) -> Grip {
    let (near, grip) = if (x - to).abs() < (x - from).abs() { ((x - to).abs(), Grip::To) } else { ((x - from).abs(), Grip::From) };
    if trimming && near <= reach { grip } else { Grip::Head }
}

fn clock(seconds: f64) -> String {
    format!("{}:{:04.1}", seconds as u64 / 60, seconds % 60.0)
}

fn blit(dc: HDC, image: &Bitmap, r: RECT) {
    if (r.right - r.left, r.bottom - r.top) == (image.w, image.ht) {
        // The smooth resize is many times slower, even when there is nothing to resize.
        return image.blit_to(dc, r.left, r.top, RECT { left: 0, top: 0, right: image.w, bottom: image.ht });
    }
    image.draw(|src| unsafe {
        SetStretchBltMode(dc, HALFTONE);
        StretchBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, src, 0, 0, image.w, image.ht, SRCCOPY);
    });
}

fn draw_trim(a: &App, t: &Trim, dc: HDC, area: RECT) {
    let px = |v: i32| v * a.scale / 96;
    let strip = timeline_rect(area, a.scale);
    ui::fill(dc, &screen_rect(area, a.scale, t.size, a.fullscreen), 0xFF000000);
    if a.fullscreen {
        return; // watching only: no timeline
    }
    let x = |s: f64| strip_x(strip, s, t.length);
    ui::rounded(dc, strip, px(4) as f32, ui::BAR, Some(ui::LINE));
    for (i, frame) in t.frames.iter().enumerate() {
        let w = (strip.right - strip.left) / 8;
        let r = RECT { left: strip.left + i as i32 * w, right: strip.left + (i as i32 + 1) * w, ..strip };
        blit(dc, frame, r);
    }
    let head = x(t.at.clamp(0.0, t.length));
    let playhead = RECT { left: head - 1, right: head + 1, top: strip.top - px(4), bottom: strip.bottom + px(4) };
    let line = RECT { top: strip.bottom + px(14), bottom: strip.bottom + px(38), ..area };
    if !t.trimming {
        ui::fill(dc, &playhead, ui::TEXT);
        ui::small(dc, &format!("{} of {}", clock(t.at), clock(t.length)), line, ui::MUTED, DT_CENTER);
        return;
    }
    // Shade what will be cut, then draw the two handles.
    for (from, to) in [(0.0, t.from), (t.to, t.length)] {
        let r = RECT { left: x(from), right: x(to), ..strip };
        if r.right - r.left > 2 {
            ui::rounded(dc, r, 1.0, 0xC0101010, None); // see-through dark
        }
    }
    for &(from, to) in &t.cuts {
        let r = RECT { left: x(from), right: x(to), ..strip };
        ui::rounded(dc, r, 1.0, 0xE0101010, Some(ui::MUTED)); // cut out: dark, outlined
    }
    ui::fill(dc, &RECT { left: x(t.from), right: x(t.to), top: strip.top - 3, bottom: strip.top }, ui::ACCENT);
    ui::fill(dc, &RECT { left: x(t.from), right: x(t.to), top: strip.bottom, bottom: strip.bottom + 3 }, ui::ACCENT);
    for at in [t.from, t.to] {
        let handle = RECT { left: x(at) - px(6), right: x(at) + px(6), top: strip.top - px(8), bottom: strip.bottom + px(8) };
        ui::rounded(dc, handle, px(5) as f32, ui::ACCENT, Some(ui::TEXT));
    }
    ui::fill(dc, &playhead, ui::TEXT);
    // Captions sit just under the timeline, so their ranges are visible.
    for c in &t.captions {
        let r = RECT { left: x(c.from), right: x(c.to), top: strip.bottom + px(4), bottom: strip.bottom + px(8) };
        ui::fill(dc, &r, ui::TEXT);
    }
    let kept: f64 = keeps(t.from, t.to, &t.cuts).iter().map(|r| r.1 - r.0).sum();
    let text = match t.cuts.len() {
        0 => format!("Keep {} to {}  ({:.1} s of {:.1} s)", clock(t.from), clock(t.to), kept, t.length),
        n => format!("Keep {} to {}, {n} cut out  ({:.1} s of {:.1} s)", clock(t.from), clock(t.to), kept, t.length),
    };
    ui::small(dc, &text, line, ui::MUTED, DT_CENTER);
}

/// "Roblox - Clip_2026-12-16_21-50-19-677" as what it shows and when: ("Roblox", "16 Dec 21:50").
fn caption(stem: &str) -> (String, String) {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (game, rest) = library::split_name(stem);
    let parts: Vec<&str> = rest.split('_').collect();
    if let [kind, date, time, tags @ ..] = parts.as_slice()
        && let [_, month, day] = date.split('-').collect::<Vec<_>>()[..]
        && let [hour, minute, ..] = time.split('-').collect::<Vec<_>>()[..]
        && let Some(month) = month.parse::<usize>().ok().and_then(|m| MONTHS.get(m.wrapping_sub(1)))
    {
        let tag = tags.first().map_or(String::new(), |t| format!("  {t}"));
        return (format!("{}{tag}", game.unwrap_or(kind)), format!("{} {month} {hour}:{minute}", day.trim_start_matches('0')));
    }
    (stem.to_string(), String::new())
}

/// A clip length in words.
fn span(seconds: u32) -> String {
    match seconds {
        60 => "minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

pub fn draw(a: &mut App, dc: HDC, area: RECT) {
    let dpi = a.scale;
    let px = |v: i32| v * dpi / 96;
    let line = |top: i32| RECT { top, bottom: top + px(24), ..area };
    if let Some(t) = &a.video.trim {
        draw_trim(a, t, dc, area);
    } else if a.video.clips.is_empty() && a.video.gallery {
        let mid = (area.top + area.bottom) / 2;
        ui::title(dc, "No screenshots yet", line(mid - px(28)), ui::TEXT, DT_CENTER);
        ui::text(dc, "They appear here when Auto-save is on.", line(mid + px(4)), ui::MUTED, DT_CENTER);
    } else if a.video.clips.is_empty() {
        let mid = (area.top + area.bottom) / 2;
        let key = hotkey::name(a.settings.clip_key);
        let (first, second) = if a.settings.replay {
            (format!("Press {key} to save the last {}", span(CLIP_LENGTHS[a.settings.length])), "Replay is on. Your clips appear here.".to_string())
        } else {
            ("Turn on Replay to clip your games".to_string(), format!("Then {key} saves the last {}.", span(CLIP_LENGTHS[a.settings.length])))
        };
        ui::title(dc, &first, line(mid - px(28)), ui::TEXT, DT_CENTER);
        let second = format!("{second} {} starts a normal recording.", hotkey::name(a.settings.record_key));
        ui::text(dc, &second, line(mid + px(4)), ui::MUTED, DT_CENTER);
    } else {
        // Keep the scroll inside the content, above the status line.
        let rows_bottom = card_rect(area, a.video.clips.len() - 1, 0, dpi).bottom + px(16);
        a.video.scroll = a.video.scroll.clamp(0, (rows_bottom - (area.bottom - px(28))).max(0));
        let mut missing = Vec::new();
        for (i, clip) in a.video.clips.iter().enumerate() {
            let r = card_rect(area, i, a.video.scroll, dpi);
            if r.bottom < area.top || r.top > area.bottom {
                continue;
            }
            if a.video.selected.contains(&i) {
                let around = RECT { left: r.left - px(6), top: r.top - px(6), right: r.right + px(6), bottom: r.bottom + px(4) };
                ui::rounded(dc, around, px(4) as f32, ui::SELECTED, Some(ui::ACCENT));
            }
            let picture = RECT { bottom: r.top + px(THUMB.1), ..r };
            let thumb = a.video.thumbs.get(&clip.path);
            if thumb.is_none() {
                missing.push(clip.path.clone());
            }
            if let Some((Some(image), _)) = thumb {
                blit(dc, image, picture);
            } else {
                ui::fill(dc, &picture, ui::BAR);
                ui::glyph(dc, if a.video.gallery { ui::glyph::PICTURE } else { ui::glyph::VIDEO }, picture, ui::MUTED);
            }
            let name = clip.path.file_stem().unwrap_or_default().to_string_lossy();
            let (title, when) = caption(&name);
            let text = |top: i32, tall: i32| RECT { left: r.left + px(2), right: r.right - px(2), top, bottom: top + px(tall) };
            ui::text(dc, &title, text(picture.bottom + px(4), 18), ui::TEXT, DT_LEFT);
            let about = thumb.map_or(0.0, |t| t.1);
            let size = match clip.bytes {
                small @ 0..100_000 => format!("{} KB", small.div_ceil(1000)),
                big => format!("{:.1} MB", big as f64 / 1e6),
            };
            let info = if when.is_empty() { size } else { format!("{when}   {size}") };
            ui::small(dc, &info, text(picture.bottom + px(22), 17), ui::MUTED, DT_LEFT);
            // How long it is, or how big the screenshot: on the picture, where players put it.
            let measure = match about {
                0.0 => String::new(),
                _ if a.video.gallery => format!("{} x {}", (about / 100_000.0) as u64, about as u64 % 100_000),
                _ => format!("{}:{:02}", about.round() as u64 / 60, about.round() as u64 % 60),
            };
            if !measure.is_empty() {
                let wide = px(12 + 7 * measure.len() as i32);
                let tag = RECT { left: picture.right - wide - px(4), right: picture.right - px(4), top: picture.bottom - px(22), bottom: picture.bottom - px(4) };
                ui::rounded(dc, tag, px(3) as f32, 0xD0101010, None);
                ui::small(dc, &measure, tag, ui::TEXT, DT_CENTER);
            }
            if clip.starred {
                let tag = RECT { left: picture.left + px(4), right: picture.left + px(28), top: picture.top + px(4), bottom: picture.top + px(28) };
                ui::rounded(dc, tag, px(3) as f32, 0xD0101010, None);
                ui::glyph(dc, ui::glyph::STAR_FULL, tag, ui::STAR);
            }
        }
        // Only a painted window gets here, so a hidden one never takes the processor from a game.
        if !missing.is_empty() && !a.main.is_null() {
            if a.video.thumbs.len() > THUMBS_KEPT {
                a.video.thumbs.clear(); // those on screen come back from the disk at once
            }
            a.video.thumbs.extend(missing.iter().map(|p| (p.clone(), (None, 0.0))));
            load_thumbs(a.main as isize, missing);
        }
        if let Some((_, thumb, _)) = scroll_bar(area, a.video.clips.len(), a.video.scroll, dpi) {
            ui::rounded(dc, thumb, px(3) as f32, if a.video.grab.is_some() { ui::MUTED } else { ui::SCROLL }, None);
        }
    }
    if let Some((from, to)) = a.video.band {
        let r = RECT { left: from.x.min(to.x), top: from.y.min(to.y), right: from.x.max(to.x), bottom: from.y.max(to.y) };
        if r.right - r.left > 2 && r.bottom - r.top > 2 {
            ui::rounded(dc, r, 2.0, ui::ACCENT & 0x30FF_FFFF, Some(ui::ACCENT));
        }
    }
    let age = last_clip_text(a);
    let status = match (a.video.busy, a.video.selected.len()) {
        (Some(busy), _) if a.video.queue.is_empty() => Some(busy.to_string()),
        (Some(busy), _) => Some(format!("{busy} {} more to go", a.video.queue.len())),
        (None, n) if n > 1 && a.video.trim.is_none() => Some(format!("{n} selected")),
        _ if !a.video.gallery && a.video.trim.is_none() => Some(age),
        _ => None,
    };
    if let Some(status) = status {
        // The whole reserved strip, so no sliver of the grid shows under it.
        let strip = RECT { top: area.bottom - px(28), bottom: area.bottom, ..area };
        ui::fill(dc, &strip, ui::CANVAS);
        let words = RECT { left: strip.left + px(16), ..strip };
        ui::small(dc, &status, words, ui::MUTED, DT_LEFT);
    }
}

/// Which card is under `at`.
fn card_at(a: &App, area: RECT, at: POINT) -> Option<usize> {
    (0..a.video.clips.len()).find(|&i| {
        let r = card_rect(area, i, a.video.scroll, a.scale);
        at.x >= r.left && at.x < r.right && at.y >= r.top && at.y < r.bottom
    })
}

/// Select every card the dragged box touches, on top of what was there.
fn select_box(a: &mut App, area: RECT, to: POINT) {
    let Some((from, _, before)) = &a.video.press else { return };
    let (from, mut picked) = (*from, before.clone());
    a.video.band = Some((from, to));
    for i in 0..a.video.clips.len() {
        let r = card_rect(area, i, a.video.scroll, a.scale);
        if from.x.min(to.x) < r.right && from.x.max(to.x) > r.left && from.y.min(to.y) < r.bottom && from.y.max(to.y) > r.top {
            picked.insert(i);
        }
    }
    a.video.selected = picked;
}

/// Mouse on a library page's content area.
pub fn mouse(area: RECT, msg: u32, wp: WPARAM, at: POINT) -> bool {
    let main = window();
    let (ctrl, shift) = (wp & 0x08 != 0, wp & 0x04 != 0);
    // Move what is held to the mouse.
    let drag = || {
        let held = app(|a| {
            let strip = timeline_rect(area, a.scale);
            let t = a.video.trim.as_mut()?;
            let grip = t.drag?;
            let s = ((at.x - strip.left) as f64 / (strip.right - strip.left) as f64 * t.length).clamp(0.0, t.length);
            let s = match grip {
                Grip::Head => {
                    t.at = s;
                    s
                }
                Grip::From => {
                    t.from = s.min(t.to - 0.5).max(0.0);
                    t.from
                }
                Grip::To => {
                    t.to = s.max(t.from + 0.5).min(t.length);
                    t.to
                }
            };
            Some((grip, s))
        });
        // Outside the app() borrow, as with_player needs.
        if let Some((Grip::Head, s)) = held {
            with_player(|p| p.seek(s));
        }
        held
    };
    let player = app(|a| a.video.trim.is_some() && !a.fullscreen);
    if app(|a| drag_scroll(a, area, msg, wp, at)) {
        unsafe {
            if msg == WM_LBUTTONUP {
                ReleaseCapture();
            } else if msg != WM_MOUSEMOVE {
                SetFocus(main);
                SetCapture(main);
            }
            InvalidateRect(main, null(), 0);
        }
        return true;
    }
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if player => {
            unsafe { SetFocus(main) };
            let grabbed = app(|a| {
                let strip = timeline_rect(area, a.scale);
                let reach = 10 * a.scale / 96;
                let Some(t) = a.video.trim.as_mut() else { return false };
                t.drag = None; // F11 during a drag hides the release
                if at.y >= strip.top - 12 && at.y <= strip.bottom + 12 {
                    let [from, to] = [t.from, t.to].map(|s| strip_x(strip, s, t.length));
                    t.drag = Some(grip(at.x, from, to, reach, t.trimming));
                }
                t.drag.is_some()
            });
            if grabbed {
                unsafe { SetCapture(main) };
                if app(|a| a.video.trim.as_ref().is_some_and(|t| t.drag == Some(Grip::Head))) {
                    with_player(|p| p.hold()); // once: a pause for every move queues up too
                }
                drag();
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            unsafe {
                SetFocus(main);
                SetCapture(main);
            }
            app(|a| {
                let hit = card_at(a, area, at);
                let before = if ctrl || shift { a.video.selected.clone() } else { BTreeSet::new() };
                match hit {
                    // Clicking one of several keeps them all, in case this is not just a click.
                    Some(i) if !(ctrl || shift) && a.video.selected.contains(&i) => {}
                    Some(i) => {
                        a.video.selected = pick(&a.video.selected, a.video.anchor, i, ctrl, shift);
                        if !shift {
                            a.video.anchor = i;
                        }
                    }
                    None => a.video.selected = before.clone(),
                }
                a.video.press = Some((at, hit, before));
            });
            crate::selection_changed();
            let double = msg == WM_LBUTTONDBLCLK && !ctrl && !shift;
            if double && app(|a| card_at(a, area, at)).is_some() {
                unsafe { ReleaseCapture() };
                app(|a| a.video.press = None);
                open_selected();
            }
        }
        WM_MOUSEMOVE if wp & 1 != 0 && player => {
            drag();
        }
        WM_MOUSEMOVE if wp & 1 != 0 => {
            app(|a| {
                let far = a.video.press.as_ref().is_some_and(|p| (p.0.x - at.x).abs() + (p.0.y - at.y).abs() > 8);
                if far || a.video.band.is_some() {
                    select_box(a, area, at);
                }
            });
            crate::selection_changed();
        }
        WM_LBUTTONUP if player => {
            unsafe { ReleaseCapture() };
            let held = drag();
            app(|a| {
                if let Some(t) = &mut a.video.trim {
                    t.drag = None;
                }
            });
            if let Some((Grip::Head, _)) = held {
                end_scrub();
            }
            // A moved handle stops the clip and shows the new edge.
            if let Some((Grip::From | Grip::To, s)) = held {
                with_player(|p| {
                    p.pause();
                    p.seek(s);
                });
                app(|a| {
                    if let Some(t) = &mut a.video.trim {
                        t.at = s;
                    }
                });
                crate::redraw_all();
            }
        }
        WM_LBUTTONUP => {
            unsafe { ReleaseCapture() };
            app(|a| {
                let dragged = a.video.band.take().is_some();
                // A plain click on one of several leaves only that one.
                if let Some((_, Some(i), before)) = a.video.press.take()
                    && !dragged
                    && before.is_empty()
                    && !ctrl
                    && !shift
                {
                    a.video.selected = BTreeSet::from([i]);
                    a.video.anchor = i;
                }
            });
            crate::selection_changed();
        }
        WM_MOUSEWHEEL => {
            let steps = ((wp >> 16) as u16 as i16 / 120) as i32;
            app(|a| a.video.scroll -= steps * 60);
        }
        _ => return false,
    }
    unsafe { InvalidateRect(main, null(), 0) };
    true
}

/// Open the clip folder, creating it first.
pub fn open_folder() {
    let dir = if app(|a| a.video.gallery) { library::screenshots() } else { library::videos() };
    match std::fs::create_dir_all(&dir) {
        Ok(()) => crate::shell("open", &dir),
        Err(e) => {
            crate::message(&e.to_string(), MB_ICONERROR);
        }
    }
}

pub fn upload_site(youtube: bool) {
    let address = if youtube { "https://www.youtube.com/upload" } else { "https://streamable.com" };
    unsafe {
        ShellExecuteW(window(), wide("open").as_ptr(), wide(address).as_ptr(), null(), null_mut(), SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_trim_mode_grabs_a_handle_and_only_near_it() {
        use super::{Grip, grip};
        for x in [0, 100, 105, 300, 500] {
            assert_eq!(grip(x, 100, 500, 10, false), Grip::Head);
        }
        assert_eq!(grip(110, 100, 500, 10, true), Grip::From);
        assert_eq!(grip(492, 100, 500, 10, true), Grip::To);
        assert_eq!(grip(111, 100, 500, 10, true), Grip::Head);
        assert_eq!(grip(300, 100, 500, 10, true), Grip::Head);
        assert_eq!(grip(106, 100, 108, 10, true), Grip::To, "the nearer of two close handles");
    }

    /// A recording of a still screen has few pictures, but the GIF lasts as long as the clip.
    #[test]
    fn a_gif_keeps_the_time_of_skipped_frames() {
        crate::media::startup().unwrap();
        let clip = std::env::temp_dir().join(format!("screenrust-gif-{}.mp4", std::process::id()));
        let format = crate::media::Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let writer = crate::media::Writer::create(&clip, format, false, false).unwrap();
        for i in 0..12 {
            writer.video(&vec![100 + i as u8 * 10; 320 * 192 * 3 / 2], i * 10).unwrap(); // 3 a second for 4 s
        }
        writer.finish().unwrap();
        let out = clip.with_extension("gif");
        super::make_gif(&clip, 1.0, 3.0, 160, 15, &out).unwrap();
        let gif = std::fs::read(&out).unwrap();
        for p in [clip, out] {
            std::fs::remove_file(p).unwrap();
        }
        let delays: Vec<u16> =
            gif.windows(6).filter(|w| w[..4] == [0x21, 0xF9, 4, 4]).map(|w| u16::from_le_bytes([w[4], w[5]])).collect();
        assert_eq!(delays.iter().sum::<u16>(), 200, "{delays:?}");
        assert!((6..=8).contains(&delays.len()), "each picture is stored once: {delays:?}");
    }

    #[test]
    fn the_scrollbar_reaches_both_ends() {
        use super::*;
        let mut a = crate::new_app();
        a.scale = 96;
        let area = RECT { left: 100, top: 50, right: 900, bottom: 600 };
        let at = |x, y| POINT { x, y };
        let add = |a: &mut App, n: usize| {
            for i in 0..n {
                a.video.clips.push(Clip { path: PathBuf::from(format!("{i}.mp4")), bytes: 1, starred: false });
            }
        };
        assert!(scroll_bar(area, 0, 0, 96).is_none());
        add(&mut a, 1);
        assert!(!drag_scroll(&mut a, area, WM_LBUTTONDOWN, 1, at(895, 100)), "one card needs no scrollbar");
        add(&mut a, 99);
        let (track, thumb, max) = scroll_bar(area, 100, 0, 96).unwrap();
        assert_eq!(thumb.top, track.top);
        assert_eq!(scroll_bar(area, 100, max, 96).unwrap().1.bottom, track.bottom);
        assert!(card_rect(area, columns(area, 96) - 1, 0, 96).right <= track.left);
        // Holding the thumb does not move it; dragging far past the ends stops there.
        assert!(drag_scroll(&mut a, area, WM_LBUTTONDOWN, 1, at(895, thumb.top + 5)));
        assert_eq!(a.video.scroll, 0);
        assert!(drag_scroll(&mut a, area, WM_MOUSEMOVE, 1, at(300, 5000)));
        assert_eq!(a.video.scroll, max);
        assert!(drag_scroll(&mut a, area, WM_MOUSEMOVE, 1, at(300, -5000)));
        assert_eq!(a.video.scroll, 0);
        assert!(drag_scroll(&mut a, area, WM_LBUTTONUP, 0, at(300, 0)));
        assert!(!drag_scroll(&mut a, area, WM_MOUSEMOVE, 1, at(895, 300)), "released");
        // A click on the track jumps there; a click on a card is not for the scrollbar.
        assert!(drag_scroll(&mut a, area, WM_LBUTTONDOWN, 1, at(895, track.bottom - 1)));
        assert_eq!(a.video.scroll, max);
        assert!(!drag_scroll(&mut a, area, WM_LBUTTONDOWN, 1, at(300, 300)));
    }

    #[test]
    fn a_hidden_window_drops_the_thumbnail_queue() {
        use super::*;
        let mut a = crate::new_app();
        let [waiting, loading, done] = ["waiting.mp4", "loading.mp4", "done.mp4"].map(PathBuf::from);
        for p in [&waiting, &loading] {
            a.video.thumbs.insert(p.clone(), (None, 0.0));
        }
        a.video.thumbs.insert(done.clone(), (Some(Bitmap::new(1, 1)), 5.0));
        forget_waiting(&mut a, std::slice::from_ref(&waiting));
        assert!(!a.video.thumbs.contains_key(&waiting), "it must ask again");
        assert!(a.video.thumbs.contains_key(&loading) && a.video.thumbs.contains_key(&done));
    }

    #[test]
    fn skipped_files_are_named() {
        let names: Vec<String> = (1..=7).map(|i| format!("{i}.mp4")).collect();
        assert!(super::skipped_text(&names[..1]).ends_with(":\n1.mp4"));
        assert!(super::skipped_text(&names).ends_with("5.mp4\nand 2 more"));
    }

    #[test]
    fn the_last_card_asks_for_its_picture_once_in_view() {
        use super::*;
        crate::gfx::gdiplus_start();
        let mut a = crate::new_app();
        a.scale = 96;
        a.main = unsafe {
            CreateWindowExW(0, wide("STATIC").as_ptr(), null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), null_mut(), null())
        };
        assert!(!a.main.is_null());
        // No such files, so nothing is decoded or kept on disk.
        a.video.clips = (0..200).map(|i| Clip { path: format!("no-such-{i}.mp4").into(), bytes: 1, starred: false }).collect();
        let last = a.video.clips[199].path.clone();
        let area = RECT { left: 0, top: 0, right: 900, bottom: 600 };
        let back = Bitmap::new(900, 600);
        back.draw(|dc| draw(&mut a, dc, area));
        assert!(a.video.thumbs.len() < 60 && !a.video.thumbs.contains_key(&last), "only cards in view");
        a.video.scroll = i32::MAX;
        back.draw(|dc| draw(&mut a, dc, area));
        let asked = a.video.thumbs.len();
        let (began, mut came) = (Instant::now(), Vec::new());
        while came.len() < asked && began.elapsed().as_secs() < 20 {
            let mut m = unsafe { std::mem::zeroed::<MSG>() };
            if unsafe { PeekMessageW(&mut m, a.main, WM_VIDEO, WM_VIDEO, PM_REMOVE) } == 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            } else if let Message::Thumbnail(path, ..) = *unsafe { Box::from_raw(m.lParam as *mut Message) } {
                came.push(path);
            }
        }
        assert!(came.contains(&last));
        assert_eq!(came.len(), asked, "each card asks once");
        unsafe { DestroyWindow(a.main) };
    }

    #[test]
    fn cuts_leave_the_rest_in_order() {
        use super::keeps;
        // 15 s clip, 12 s to 14 s cut out.
        assert_eq!(keeps(0.0, 15.0, &[(12.0, 14.0)]), [(0.0, 12.0), (14.0, 15.0)]);
        // Cuts given out of order or overlapping still work; the ends can be trimmed too.
        assert_eq!(keeps(1.0, 10.0, &[(6.0, 8.0), (2.0, 4.0), (3.0, 5.0)]), [(1.0, 2.0), (5.0, 6.0), (8.0, 10.0)]);
        // A cut at the start or end leaves one piece; cutting everything leaves none.
        assert_eq!(keeps(0.0, 15.0, &[(0.0, 3.0)]), [(3.0, 15.0)]);
        assert!(keeps(0.0, 5.0, &[(0.0, 5.0)]).is_empty());
    }

    #[test]
    fn the_viewer_keeps_each_videos_shape() {
        use super::screen_rect;
        let area = windows_sys::Win32::Foundation::RECT { left: 0, top: 54, right: 1000, bottom: 560 };
        for (w, h) in [(1280u32, 720u32), (360, 640), (1000, 1000), (2560, 1080)] {
            let r = screen_rect(area, 96, (w, h), false);
            let (rw, rh) = ((r.right - r.left) as f64, (r.bottom - r.top) as f64);
            assert!((rw / rh - w as f64 / h as f64).abs() < 0.03, "{w}x{h} came out {rw}x{rh}");
            assert!(r.left >= 0 && r.right <= 1000 && r.top >= area.top && r.bottom <= area.bottom);
        }
    }

    #[test]
    fn fullscreen_uses_the_whole_area() {
        use super::screen_rect;
        let area = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 1000, bottom: 560 };
        let r = screen_rect(area, 96, (1280, 720), true);
        let (w, h) = ((r.right - r.left) as f64, (r.bottom - r.top) as f64);
        assert!((w / h - 16.0 / 9.0).abs() < 0.03, "shape kept: {w}x{h}");
        assert_eq!((r.top + r.bottom) / 2, 280, "centered in the whole area");
        assert!(r.left >= 0 && r.right <= 1000 && r.top >= 0 && r.bottom <= 560);
    }

    /// Auto-clean removes from the end of this list, so its order decides which clips go.
    #[test]
    fn files_come_newest_first() {
        let dir = std::env::temp_dir().join(format!("screenrust-order-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, age) in [("old.mp4", 300), ("new.mp4", 10), ("middle.MP4", 60), ("shot.png", 1)] {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age)).unwrap();
        }
        let names: Vec<_> =
            super::files(&dir, &["mp4"]).iter().map(|c| c.1.path.file_name().unwrap().to_os_string()).collect();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(names, ["new.mp4", "middle.MP4", "old.mp4"]);
    }

    #[test]
    fn a_clip_becomes_a_gif() {
        use super::make_gif;
        let _ = crate::media::startup();
        let f = crate::media::Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let dir = std::env::temp_dir();
        let id = std::process::id();
        let clip = dir.join(format!("screenrust-gif-in-{id}.mp4"));
        let out = dir.join(format!("screenrust-gif-out-{id}.gif"));
        let writer = crate::media::Writer::create(&clip, f, false, false).unwrap();
        let grey = vec![150u8; 320 * 192 * 3 / 2];
        for i in 0..30 {
            writer.video(&grey, i).unwrap();
        }
        writer.finish().unwrap();
        make_gif(&clip, 0.0, 0.8, 160, 10, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        std::fs::remove_file(&clip).unwrap();
        std::fs::remove_file(&out).unwrap();
        assert_eq!(&bytes[..6], b"GIF89a");
        assert!(bytes.len() > 100);
    }

    /// The address goes to curl unseen by other programs, and still has to arrive.
    #[test]
    fn uploads_reach_the_address() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/hook/secret?wait=true", server.local_addr().unwrap());
        let answer = std::thread::spawn(move || {
            let (mut caller, _) = server.accept().unwrap();
            let (mut seen, mut part) = (Vec::new(), [0; 4096]);
            while !String::from_utf8_lossy(&seen).contains("picture bytes") {
                let n = caller.read(&mut part).unwrap();
                assert!(n > 0, "the file never came");
                seen.extend_from_slice(&part[..n]);
            }
            caller.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone").unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        let file = std::env::temp_dir().join(format!("screenrust-up & ü-{}.txt", std::process::id()));
        std::fs::write(&file, "picture bytes").unwrap();
        let reply = super::curl_upload(&address, "files[0]", &file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(reply.as_deref(), Ok("done"));
        assert!(answer.join().unwrap().starts_with("POST /hook/secret?wait=true "));
    }

    #[test]
    fn a_clip_is_sent_whole_only_when_it_may_fit() {
        use super::attempts;
        const NEVER: u64 = u64::MAX;
        assert_eq!(attempts(9_000_000, 20, NEVER), [None]);
        assert_eq!(attempts(61_000_000, 20, NEVER), [Some(19_500_000), Some(9_750_000)]);
        assert_eq!(attempts(30_000_000, 50, NEVER), [None, Some(19_500_000), Some(9_750_000)]);
        // Refused at 30 MB before, so neither the clip nor a 50 MB copy goes out again.
        assert_eq!(attempts(61_000_000, 50, 30_000_000), [Some(19_500_000), Some(9_750_000)]);
        assert_eq!(attempts(9_000_000, 20, 8_000_000), []);
    }

    /// A smaller copy is only made if curl's words for "too large" are the ones looked for.
    #[test]
    fn a_refused_size_is_recognised() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/hook", server.local_addr().unwrap());
        let answer = std::thread::spawn(move || {
            let (mut caller, _) = server.accept().unwrap();
            let (mut seen, mut part) = (Vec::new(), [0; 4096]);
            while !String::from_utf8_lossy(&seen).contains("picture bytes") {
                let n = caller.read(&mut part).unwrap();
                assert!(n > 0, "the file never came");
                seen.extend_from_slice(&part[..n]);
            }
            caller.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let file = std::env::temp_dir().join(format!("screenrust-413-{}.txt", std::process::id()));
        std::fs::write(&file, "picture bytes").unwrap();
        let reply = super::curl_upload(&address, "files[0]", &file).map_err(super::discord_error);
        std::fs::remove_file(&file).unwrap();
        answer.join().unwrap();
        assert_eq!(reply, Err(super::TOO_BIG.to_string()));
    }

    #[test]
    fn the_webhook_is_asked_for_the_link() {
        assert_eq!(super::with_wait("https://d/1/x"), "https://d/1/x?wait=true");
        assert_eq!(super::with_wait("https://d/1/x?thread_id=2"), "https://d/1/x?thread_id=2&wait=true");
    }

    #[test]
    fn file_names_become_titles() {
        let two = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(super::caption("Clip_2026-12-06_21-50-19-677"), two("Clip", "6 Dec 21:50"));
        assert_eq!(super::caption("Portal 2 - Clip_2026-01-16_21-50-19-677_trim"), two("Portal 2  trim", "16 Jan 21:50"));
        for odd in ["my best_one_yet", "a_2026-13-01_1-2", "", "Clip_-_-", "é_ü_ñ"] {
            assert_eq!(super::caption(odd), two(odd, ""));
        }
    }

    #[test]
    fn ages_read_naturally() {
        use super::ago;
        assert_eq!(ago(2), "just now");
        assert_eq!(ago(45), "45 s ago");
        assert_eq!(ago(125), "2 min ago");
        assert_eq!(ago(3 * 3600 + 5 * 60 + 9), "3 h 5 min ago");
        assert_eq!(ago(3 * 86400 + 5), "3 days ago");
    }

    #[test]
    fn ctrl_adds_shift_ranges_plain_click_replaces() {
        use super::pick;
        use std::collections::BTreeSet;
        let set = |v: &[usize]| v.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(pick(&set(&[1, 2]), 1, 5, false, false), set(&[5]));
        assert_eq!(pick(&set(&[1, 2]), 1, 5, true, false), set(&[1, 2, 5]));
        assert_eq!(pick(&set(&[1, 2]), 1, 2, true, false), set(&[1]));
        assert_eq!(pick(&set(&[5]), 5, 2, false, true), set(&[2, 3, 4, 5]));
        assert_eq!(pick(&set(&[0]), 3, 4, true, true), set(&[0, 3, 4]));
    }

    #[test]
    fn fullscreen_games_count_and_browsers_do_not() {
        use super::looks_like_game;
        assert!(looks_like_game(r"C:\Games\RobloxPlayerBeta.exe", true));
        assert!(!looks_like_game(r"C:\Games\RobloxPlayerBeta.exe", false));
        assert!(!looks_like_game(r"C:\Program Files\LibreWolf\librewolf.exe", true));
        assert!(!looks_like_game("ScreenRust5.exe", true));
    }
}

#[cfg(test)]
mod live {
    /// Uploads SCREENRUST_UPLOAD to Litterbox for one hour, the way the app does.
    #[test]
    #[ignore]
    fn litterbox_upload() {
        let path = std::path::PathBuf::from(std::env::var_os("SCREENRUST_UPLOAD").expect("SCREENRUST_UPLOAD"));
        let started = std::time::Instant::now();
        let link = super::run_curl("https://litterbox.catbox.moe/resources/internals/api.php", Some("1h"), &path);
        println!("link {link:?} in {:.1} s", started.elapsed().as_secs_f64());
        assert!(link.is_ok());
    }

    /// Writes a plain grey, silent clip to SCREENRUST_UPLOAD: nothing from this PC is in it.
    #[test]
    #[ignore]
    fn make_blank_clip() {
        let path = std::path::PathBuf::from(std::env::var_os("SCREENRUST_UPLOAD").expect("SCREENRUST_UPLOAD"));
        crate::media::startup().unwrap();
        let format = crate::media::Format { width: 640, height: 360, fps: 30, bitrate: 500_000 };
        let writer = crate::media::Writer::create(&path, format, true, false).unwrap();
        let grey = vec![128u8; 640 * 360 * 3 / 2];
        for frame in 0..90 {
            writer.video(&grey, frame).unwrap();
            writer.audio(&[0i16; 3200], frame * 1600).unwrap();
        }
        writer.finish().unwrap();
    }
}
