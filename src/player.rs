//! Plays a clip, with sound, inside a child window (Media Foundation's MFPlay).
use crate::gfx::wide;
use std::{path::Path, ptr::null, ptr::null_mut};
use windows::{
    Win32::Foundation::{BOOL, HWND},
    Win32::Media::MediaFoundation::*,
    core::{GUID, HSTRING, PROPVARIANT, Result},
};
use windows_sys::Win32::{Foundation::RECT, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

/// MFPlay's time unit is 100 ns.
const SECOND: f64 = 10_000_000.0;

pub struct Player {
    media: IMFPMediaPlayer,
    surface: windows_sys::Win32::Foundation::HWND,
    pub playing: bool,
}

use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::HWND as HWND2;
use windows_sys::Win32::Graphics::Gdi::ValidateRect;

static OLD_PROC: AtomicIsize = AtomicIsize::new(0);

/// A plain control would paint its own background over the picture on every repaint.
unsafe extern "system" fn surface_proc(hwnd: HWND2, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                ValidateRect(hwnd, null());
                0
            }
            _ => CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(OLD_PROC.load(Relaxed)), hwnd, msg, wp, lp),
        }
    }
}

impl Player {
    /// Create the video surface inside `parent` at `r` and load `path`, paused.
    pub fn open(parent: windows_sys::Win32::Foundation::HWND, path: &Path, r: RECT) -> Result<Player> {
        crate::media::startup()?;
        unsafe {
            let surface = CreateWindowExW(
                0, wide("STATIC").as_ptr(), null(), WS_CHILD | WS_VISIBLE,
                r.left, r.top, r.right - r.left, r.bottom - r.top, parent, null_mut(),
                GetModuleHandleW(null()), null(),
            );
            let new: unsafe extern "system" fn(HWND2, u32, usize, isize) -> isize = surface_proc;
            OLD_PROC.store(SetWindowLongPtrW(surface, GWLP_WNDPROC, new as usize as isize), Relaxed);
            let mut media = None;
            let made = MFPCreateMediaPlayer(
                &HSTRING::from(path.as_os_str()), BOOL(0), MFP_CREATION_OPTIONS(0), None, HWND(surface),
                Some(&mut media),
            );
            match (made, media) {
                (Ok(()), Some(media)) => Ok(Player { media, surface, playing: false }),
                (made, _) => {
                    DestroyWindow(surface);
                    Err(made.err().unwrap_or_else(windows::core::Error::empty))
                }
            }
        }
    }

    pub fn play(&mut self) {
        self.playing = unsafe { self.media.Play() }.is_ok();
    }

    pub fn pause(&mut self) {
        let _ = unsafe { self.media.Pause() };
        self.playing = false;
    }

    /// Stand still while the slider moves; `playing` stays, so `play` goes on from there.
    /// Each seek of a running clip takes about 0.2 s, and a drag would queue seconds of them.
    pub fn hold(&self) {
        let _ = unsafe { self.media.Pause() };
    }

    pub fn seek(&self, seconds: f64) {
        let at = PROPVARIANT::from((seconds.max(0.0) * SECOND) as i64);
        // Ignored until the file has finished opening.
        let _ = unsafe { self.media.SetPosition(&GUID::zeroed(), &at) };
    }

    pub fn volume(&self, percent: u32) {
        let _ = unsafe { self.media.SetVolume(percent.min(100) as f32 / 100.0) };
    }

    pub fn mute(&self, muted: bool) {
        let _ = unsafe { self.media.SetMute(BOOL::from(muted)) };
    }

    /// One frame forward, paused.
    pub fn step(&mut self, seconds: f64) {
        self.pause();
        if let Some(at) = self.position() {
            self.seek(at + seconds);
        }
    }

    pub fn position(&self) -> Option<f64> {
        let value = unsafe { self.media.GetPosition(&GUID::zeroed()) }.ok()?;
        i64::try_from(&value).ok().map(|t| t as f64 / SECOND)
    }

    /// Follow the window: move the surface and redraw the frame.
    pub fn place(&self, r: RECT) {
        unsafe {
            SetWindowPos(self.surface, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER);
            let _ = self.media.UpdateVideo();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.media.Shutdown();
            DestroyWindow(self.surface);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Wait for `done`, at most `limit`, while the player's messages run.
    fn pump(limit: Duration, done: impl Fn() -> bool) -> Duration {
        let start = Instant::now();
        while !done() && start.elapsed() < limit {
            unsafe {
                let mut m: MSG = std::mem::zeroed();
                while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        start.elapsed()
    }

    /// Opens a window: cargo test --release dragging_back -- --ignored --nocapture
    #[test]
    #[ignore]
    fn dragging_back_does_not_queue_seeks() {
        crate::media::startup().unwrap();
        let clip = std::env::temp_dir().join(format!("screenrust-drag-{}.mp4", std::process::id()));
        let format = crate::media::Format { width: 1920, height: 1080, fps: 60, bitrate: 12_000_000 };
        let writer = crate::media::Writer::create(&clip, format, false, false).unwrap();
        let mut picture = vec![128u8; 1920 * 1080 * 3 / 2];
        for i in 0..600usize {
            for (n, p) in picture[..1920 * 1080].iter_mut().enumerate() {
                *p = ((n / 1920 + i * 3) ^ (n % 1920 + i * 5)) as u8;
            }
            writer.video(&picture, i as u64).unwrap();
        }
        writer.finish().unwrap();
        unsafe {
            let parent = CreateWindowExW(
                0, wide("STATIC").as_ptr(), null(), WS_POPUP | WS_VISIBLE, 0, 0, 640, 360, null_mut(), null_mut(),
                GetModuleHandleW(null()), null(),
            );
            let mut p = Player::open(parent, &clip, RECT { left: 0, top: 0, right: 640, bottom: 360 }).unwrap();
            p.mute(true);
            let at = |p: &Player| p.position().unwrap_or(0.0);
            p.play();
            pump(Duration::from_secs(10), || at(&p) > 0.2);
            p.seek(8.0);
            pump(Duration::from_secs(10), || at(&p) > 8.2);
            // One second of dragging from 8 s back to 1 s, a mouse move every 8 ms.
            p.hold();
            for i in 1..=125 {
                p.seek(8.0 - i as f64 * 7.0 / 125.0);
                pump(Duration::from_millis(8), || false);
            }
            p.play();
            // Queued seeks would still be running after two seconds, far from 1 s.
            pump(Duration::from_secs(2), || false);
            let later = at(&p);
            assert!(p.media.GetMute().unwrap().as_bool(), "muted before the file had opened");
            drop(p);
            DestroyWindow(parent);
            std::fs::remove_file(clip).unwrap();
            println!("two seconds after a drag to 1 s: {later:.2} s");
            assert!((1.8..3.2).contains(&later), "it plays on from there: {later}");
        }
    }
}
