//! Checking GitHub for a newer ScreenRust, and installing it.
use crate::library;
use std::path::{Path, PathBuf};
use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};

/// Posted with a found release: lParam owns a `Box<Option<(version, url)>>`.
pub const WM_UPDATE: u32 = WM_APP + 8;
/// Posted when the new exe is downloaded: lParam owns a `Box<Result<PathBuf, String>>`.
pub const WM_UPDATED: u32 = WM_APP + 9;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const API: &str = "https://api.github.com/repos/BiggestGMG/ScreenRust/releases/latest";

/// Whether `latest` is a newer release than `current` ("v15.3.10" beats "15.3.9").
pub fn newer(latest: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u32> {
        v.trim().trim_start_matches('v').split('.').map(|p| p.trim().parse().unwrap_or(0)).collect()
    };
    let (a, b) = (parts(latest), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn post<T>(target: isize, message: u32, value: T) {
    let boxed = Box::into_raw(Box::new(value));
    unsafe {
        if PostMessageW(target as HWND, message, 0, boxed as isize) == 0 {
            drop(Box::from_raw(boxed));
        }
    }
}

/// Windows ships curl, so the network needs no extra code.
fn curl(args: &[&str]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let out = std::process::Command::new(format!(r"{system}\System32\curl.exe"))
        .creation_flags(NO_WINDOW)
        .args(["--silent", "--show-error", "--fail", "--location", "--max-time", "30"])
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Look for a newer release in the background. The answer arrives as WM_UPDATE.
pub fn check(main: HWND) {
    let target = main as isize;
    std::thread::spawn(move || {
        let found = curl(&["--header", "User-Agent: ScreenRust", API]).ok().and_then(|body| {
            let version = library::json_value(&body, "tag_name")?;
            let url = body
                .split("\"browser_download_url\":\"")
                .skip(1)
                .filter_map(|rest| rest.split('"').next())
                .find(|u| u.to_ascii_lowercase().ends_with(".exe"))?
                .to_string();
            Some((version, url))
        });
        post(target, WM_UPDATE, found);
    });
}

/// Fetch the new exe in the background. The result arrives as WM_UPDATED.
fn download(main: HWND, url: String) {
    let target = main as isize;
    std::thread::spawn(move || {
        let out = library::data_dir().join("update").join("ScreenRust15.exe");
        let text = out.to_string_lossy().into_owned();
        let result = std::fs::create_dir_all(out.parent().unwrap_or(&out))
            .map_err(|e| e.to_string())
            .and_then(|()| {
                let _ = std::fs::remove_file(&out);
                curl(&["--output", &text, &url]).map(|_| out.clone())
            });
        post(target, WM_UPDATED, result);
    });
}

/// The running exe cannot be replaced, so a short script waits for the exit,
/// copies the new file over it, and starts it again.
fn install(new: &Path) {
    let Ok(exe) = std::env::current_exe() else {
        crate::message("Could not find where ScreenRust runs from.", MB_ICONWARNING);
        return;
    };
    let script = new.parent().unwrap_or(Path::new(".")).join("restart.cmd");
    let text = format!(
        "@echo off\r\nping -n 4 127.0.0.1 >nul\r\ncopy /y \"{}\" \"{}\" >nul\r\nstart \"\" \"{}\"\r\ndel \"%~f0\"\r\n",
        new.display(),
        exe.display(),
        exe.display()
    );
    if std::fs::write(&script, text).is_err() {
        crate::message("Could not write the update script.", MB_ICONWARNING);
        return;
    }
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let started = std::process::Command::new("cmd")
        .args(["/c", &script.to_string_lossy()])
        .creation_flags(NO_WINDOW)
        .spawn();
    if started.is_err() {
        crate::message("Could not start the update script.", MB_ICONWARNING);
        return;
    }
    unsafe { DestroyWindow(crate::window()) };
}

/// The answers to the two background steps.
pub fn handle(message: u32, lp: LPARAM) {
    if message == WM_UPDATE {
        let found = unsafe { *Box::from_raw(lp as *mut Option<(String, String)>) };
        let Some((version, url)) = found else { return };
        if !newer(&version, VERSION) {
            return;
        }
        let text = format!(
            "ScreenRust {version} is available. You have {VERSION}.\n\nDownload and install it now? ScreenRust will restart."
        );
        if crate::message(&text, MB_YESNO | MB_ICONQUESTION) == IDYES {
            download(crate::window(), url);
        }
    } else {
        let result = unsafe { *Box::from_raw(lp as *mut Result<PathBuf, String>) };
        match result {
            Ok(new) => install(&new),
            Err(e) => {
                crate::message(&format!("The update could not be downloaded: {e}"), MB_ICONWARNING);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("v15.3.10", "15.3.9"));
        assert!(newer("v16.0.0", "15.9.9"));
        assert!(newer("v15.4", "15.3.9"));
        assert!(!newer("v15.3.3", "v15.3.3"));
        assert!(!newer("v15.3", "15.3.1"));
        assert!(!newer("junk", "15.3.1"));
    }
}
