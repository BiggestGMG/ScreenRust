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

    pub fn seek(&self, seconds: f64) {
        let at = PROPVARIANT::from((seconds.max(0.0) * SECOND) as i64);
        // Ignored until the file has finished opening.
        let _ = unsafe { self.media.SetPosition(&GUID::zeroed(), &at) };
    }

    pub fn volume(&self, percent: u32) {
        let _ = unsafe { self.media.SetVolume(percent.min(100) as f32 / 100.0) };
    }

    pub fn speed(&self, rate: f32) {
        let _ = unsafe { self.media.SetRate(rate) };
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
