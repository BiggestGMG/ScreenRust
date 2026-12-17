//! Encodes auto-saved PNGs on a background thread, so the editor never waits for the disk.
use crate::gfx::{self, Bitmap};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::{cell::RefCell, thread::JoinHandle};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

/// Posted to the window when a save fails; lParam owns a `Box<String>`.
pub const WM_SAVE_FAILED: u32 = WM_APP + 3;

struct Job(Bitmap, PathBuf);

thread_local! {
    static WRITER: RefCell<Option<(Sender<Job>, JoinHandle<()>)>> = const { RefCell::new(None) };
}

fn start(window: isize) -> (Sender<Job>, JoinHandle<()>) {
    let (send, receive) = channel::<Job>();
    let thread = std::thread::spawn(move || {
        while let Ok(mut job) = receive.recv() {
            // Quick pen strokes queue several versions of one file: only the last matters.
            let mut queued = Vec::new();
            while let Ok(next) = receive.try_recv() {
                if next.1 != job.1 {
                    queued.push(std::mem::replace(&mut job, next));
                } else {
                    job = next;
                }
            }
            queued.push(job);
            for Job(image, path) in queued {
                let folder = path.parent().map(std::fs::create_dir_all);
                let result = match folder {
                    Some(Err(e)) => Err(e.to_string()),
                    _ => gfx::save(&image, &path),
                };
                if let Err(e) = result {
                    let text = Box::into_raw(Box::new(e));
                    unsafe { PostMessageW(window as HWND, WM_SAVE_FAILED, 0, text as isize) };
                }
            }
        }
    });
    (send, thread)
}

pub fn save(window: HWND, image: Bitmap, path: PathBuf) {
    WRITER.with_borrow_mut(|w| {
        let (send, _) = w.get_or_insert_with(|| start(window as isize));
        // The thread only ends when this sender is dropped, so sending cannot fail.
        let _ = send.send(Job(image, path));
    });
}

/// Finish pending saves before the process exits.
pub fn finish() {
    if let Some((send, thread)) = WRITER.take() {
        drop(send);
        let _ = thread.join();
    }
}
