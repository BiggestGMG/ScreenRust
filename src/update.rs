//! Checking GitHub for a newer ScreenRust, and installing it.
use crate::library;
use std::path::{Path, PathBuf};
use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};

/// Posted with a found release: lParam owns a `Box<(bool, Result<Found, error>)>`.
/// The bool is true for a check the user asked for, which reports its outcome.
pub const WM_UPDATE: u32 = WM_APP + 8;
/// Posted when the new exe is downloaded: lParam owns a `Box<Result<PathBuf, String>>`.
pub const WM_UPDATED: u32 = WM_APP + 9;

pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));
const HOME: &str = "https://github.com/BiggestGMG/ScreenRust/releases/download/";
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

/// A release: its version, the address of its exe, and the exe's SHA-256.
type Found = (String, String, String);

/// Read GitHub's answer. Each file's checksum comes before its address.
fn release(body: &str) -> Result<Found, String> {
    let version = library::json_value(body, "tag_name").ok_or("the release has no version")?;
    let mut parts = body.split("\"browser_download_url\":\"");
    let mut before = parts.next().unwrap_or_default();
    for rest in parts {
        let url = rest.split('"').next().unwrap_or_default();
        if url.to_ascii_lowercase().ends_with(".exe") {
            if !url.starts_with(HOME) {
                return Err("the download is not from the ScreenRust page".into());
            }
            // Only this file's part, so another file's checksum is never taken for it.
            let digest = before.rsplit_once("\"digest\":\"sha256:").and_then(|(_, d)| d.split('"').next());
            let digest = digest.filter(|d| d.len() == 64).ok_or("the release has no checksum")?;
            return Ok((version, url.to_string(), digest.to_ascii_lowercase()));
        }
        before = rest;
    }
    Err("the release has no exe to download".into())
}

/// The SHA-256 of a file, by the tool Windows ships for it.
fn sha256(path: &Path) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let out = std::process::Command::new(format!(r"{system}\System32\certutil.exe"))
        .creation_flags(0x0800_0000) // no console window
        .arg("-hashfile")
        .arg(path)
        .arg("SHA256")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    // The words around it are in the language of Windows; the hash is the line of 64 digits.
    text.lines().map(|l| l.replace(' ', "").trim().to_string()).find(|l| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit()))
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
pub fn check(main: HWND, manual: bool) {
    let target = main as isize;
    std::thread::spawn(move || {
        let found = curl(&["--header", "User-Agent: ScreenRust", API]).and_then(|body| release(&body));
        post(target, WM_UPDATE, (manual, found));
    });
}

/// Fetch the new exe in the background. The result arrives as WM_UPDATED.
fn download(main: HWND, url: String, digest: String) {
    let target = main as isize;
    std::thread::spawn(move || {
        let out = library::data_dir().join("update").join("ScreenRust15.exe");
        let text = out.to_string_lossy().into_owned();
        let result = std::fs::create_dir_all(out.parent().unwrap_or(&out))
            .map_err(|e| e.to_string())
            .and_then(|()| {
                let _ = std::fs::remove_file(&out);
                curl(&["--output", &text, &url])
            })
            .and_then(|_| match sha256(&out) {
                Some(got) if got == digest => Ok(out.clone()),
                _ => {
                    let _ = std::fs::remove_file(&out);
                    Err("the file does not match its checksum, so it was not installed".to_string())
                }
            });
        post(target, WM_UPDATED, result);
    });
}

/// The running exe cannot be replaced, so a short script waits for the exit,
/// copies the new file over it, and starts it again.
fn install(new: &Path) {
    // The restart must not throw away unsaved work; a cancelled question keeps the old version.
    if !crate::may_discard() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        crate::message("Could not find where ScreenRust runs from.", MB_ICONWARNING);
        return;
    };
    let script = new.parent().unwrap_or(Path::new(".")).join("restart.cmd");
    // The old exe stays locked until the process is gone, so retry the copy instead of
    // trusting one fixed wait. Ten tries is about twenty seconds.
    let text = format!(
        "@echo off\r\nset tries=0\r\n:retry\r\nping -n 3 127.0.0.1 >nul\r\ncopy /y \"{}\" \"{}\" >nul 2>&1\r\nif not errorlevel 1 goto start\r\nset /a tries+=1\r\nif %tries% lss 10 goto retry\r\n:start\r\nstart \"\" \"{}\"\r\n(goto) 2>nul & del \"%~f0\"\r\n",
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
        let (manual, found) = unsafe { *Box::from_raw(lp as *mut (bool, Result<Found, String>)) };
        match found {
            Ok((version, url, digest)) if newer(&version, VERSION) => {
                let text = format!(
                    "ScreenRust {version} is available. You have {VERSION}.\n\nDownload and install it now? ScreenRust will restart."
                );
                if crate::message(&text, MB_YESNO | MB_ICONQUESTION) == IDYES {
                    download(crate::window(), url, digest);
                }
            }
            Ok(_) if manual => {
                crate::message(&format!("ScreenRust {VERSION} is the latest version."), MB_ICONINFORMATION);
            }
            Ok(_) => {}
            Err(e) if manual => {
                crate::message(&format!("Could not check for updates: {e}"), MB_ICONWARNING);
            }
            Err(_) => {}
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
    use super::*;

    #[test]
    fn a_release_needs_its_own_checksum_and_address() {
        let file = |name: &str, digest: &str| format!(r#"{{"name":"{name}","digest":{digest},"browser_download_url":"{HOME}v16.0.0/{name}"}}"#);
        let body = |files: &[String]| format!(r#"{{"tag_name":"v16.0.0","assets":[{}]}}"#, files.join(","));
        let sum = |c: &str| format!("\"sha256:{}\"", c.repeat(64));
        let found = release(&body(&[file("notes.txt", &sum("b")), file("ScreenRust15.exe", &sum("A"))])).unwrap();
        assert_eq!(found, ("v16.0.0".into(), format!("{HOME}v16.0.0/ScreenRust15.exe"), "a".repeat(64)));
        assert!(release(&body(&[file("notes.txt", &sum("b")), file("ScreenRust15.exe", "null")])).is_err());
        assert!(release(&body(&[file("ScreenRust15.exe", &sum("a"))]).replace("BiggestGMG", "someone")).is_err());
        assert!(release("{}").is_err());
    }

    #[test]
    fn files_are_hashed() {
        let file = std::env::temp_dir().join(format!("screenrust-hash-{}", std::process::id()));
        std::fs::write(&file, "abc").unwrap();
        let hash = sha256(&file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(hash.as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!(sha256(&file), None);
    }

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
