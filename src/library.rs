//! Where files live, which clips are starred, the storage limit and the backup copy.
use crate::gfx::wide;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows_sys::Win32::{Storage::FileSystem::GetDriveTypeW, UI::Shell::*};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Folder {
    Screenshots,
    Videos,
    Backup,
}

fn data() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ScreenRust")
}

fn lines(file: &str) -> Vec<String> {
    std::fs::read_to_string(data().join(file)).unwrap_or_default().lines().map(str::to_string).collect()
}

fn write_lines(file: &str, lines: impl IntoIterator<Item = String>) {
    let text: String = lines.into_iter().map(|l| l + "\n").collect();
    // Losing these only loses a preference.
    let _ = std::fs::create_dir_all(data());
    let _ = std::fs::write(data().join(file), text);
}

fn key(folder: Folder) -> &'static str {
    match folder {
        Folder::Screenshots => "screenshots=",
        Folder::Videos => "videos=",
        Folder::Backup => "backup=",
    }
}

fn pictures() -> PathBuf {
    crate::known_folder(&FOLDERID_Pictures).join("ScreenRust")
}

/// Video fills drives, so it goes to a fixed D: drive when there is one.
fn default(folder: Folder) -> Option<PathBuf> {
    match folder {
        Folder::Screenshots => Some(pictures().join("Screenshots")),
        Folder::Videos => {
            const FIXED: u32 = 3;
            Some(if unsafe { GetDriveTypeW(wide("D:\\").as_ptr()) } == FIXED {
                PathBuf::from(r"D:\ScreenRust\Videos")
            } else {
                pictures().join("Videos")
            })
        }
        Folder::Backup => None,
    }
}

fn chosen(folder: Folder) -> Option<PathBuf> {
    lines("folders.txt").iter().find_map(|l| l.strip_prefix(key(folder))).map(PathBuf::from)
}

/// The folder in use; only the backup folder can be unset.
pub fn folder(folder: Folder) -> Option<PathBuf> {
    chosen(folder).or_else(|| default(folder))
}

pub fn screenshots() -> PathBuf {
    folder(Folder::Screenshots).unwrap_or_else(pictures)
}

pub fn videos() -> PathBuf {
    folder(Folder::Videos).unwrap_or_else(pictures)
}

pub fn set_folder(which: Folder, path: Option<&Path>) {
    let mut kept: Vec<String> = lines("folders.txt").into_iter().filter(|l| !l.starts_with(key(which))).collect();
    if let Some(p) = path {
        kept.push(format!("{}{}", key(which), p.display()));
    }
    write_lines("folders.txt", kept);
}

fn move_matching(from: &Path, to: &Path, wanted: impl Fn(&str) -> bool) {
    if from == to {
        return;
    }
    for entry in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let target = to.join(&name);
        // Never overwrite; a file that cannot move simply stays where it was.
        if wanted(&name) && !target.exists() && std::fs::create_dir_all(to).is_ok() {
            let across_drives = std::fs::rename(entry.path(), &target).is_err();
            if across_drives && std::fs::copy(entry.path(), &target).is_ok() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Move files written by earlier versions into the new folders.
pub fn migrate() {
    if chosen(Folder::Screenshots).is_none() {
        move_matching(&pictures(), &screenshots(), |n| n.starts_with("Snip_"));
    }
    if chosen(Folder::Videos).is_none() {
        let old = crate::known_folder(&FOLDERID_Videos).join("ScreenRust");
        move_matching(&old, &videos(), |n| n.starts_with("Clip_") || n.starts_with("Recording_"));
    }
}

/// A window title or program name made safe to put in front of a file name.
pub fn label(title: &str) -> String {
    let safe: String = title
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c })
        .collect();
    let words = safe.split_whitespace().filter(|w| *w != "-").collect::<Vec<_>>().join(" ");
    words.chars().take(28).collect::<String>().trim_end_matches(['.', ' ']).to_string()
}

/// The string value of `key` in a JSON reply, without a JSON parser.
pub fn json_value(body: &str, key: &str) -> Option<String> {
    let start = body.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let rest = &body[start..];
    Some(rest[..rest.find('"')?].to_string())
}

/// (game, the rest) of a file name like "Roblox - Clip_2026-..".
pub fn split_name(stem: &str) -> (Option<&str>, &str) {
    match stem.split_once(" - ") {
        Some((game, rest)) => (Some(game), rest),
        None => (None, stem),
    }
}

pub fn stars() -> HashSet<String> {
    lines("stars.txt").into_iter().collect()
}

/// Games played before, newest first: exe names without ".exe".
pub fn usual_games() -> Vec<String> {
    lines("games.txt")
}

/// Put a game at the front of the usual list, so it is found even in a window.
pub fn remember_game(name: &str) {
    let name = name.trim().to_lowercase();
    if name.is_empty() || usual_games().first().is_some_and(|g| *g == name) {
        return;
    }
    write_lines("games.txt", remembered(usual_games(), &name));
}

fn remembered(mut all: Vec<String>, name: &str) -> Vec<String> {
    all.retain(|g| g != name);
    all.insert(0, name.to_string());
    all.truncate(20);
    all
}

/// The folder ScreenRust keeps its own files in.
pub fn data_dir() -> PathBuf {
    data()
}

/// Keep the Discord webhook in upload.txt, or forget it with an empty URL.
pub fn set_discord_webhook(url: &str) {
    let url = url.trim();
    let mut kept: Vec<String> = lines("upload.txt").into_iter().filter(|l| !l.starts_with("discord=")).collect();
    if !url.is_empty() {
        kept.push(format!("discord={url}"));
    }
    write_lines("upload.txt", kept);
}

/// The Discord webhook, if one has been set.
pub fn discord_webhook() -> Option<String> {
    lines("upload.txt")
        .iter()
        .find_map(|l| l.strip_prefix("discord="))
        .map(str::trim)
        .filter(|url| url.starts_with("https://"))
        .map(str::to_string)
}

/// The clips sent to Discord since the last new batch, oldest first. The link is empty if sending failed.
pub fn batch() -> Vec<(PathBuf, String)> {
    lines("batch.txt").iter().filter_map(|l| l.split_once('\t')).map(|(p, link)| (p.into(), link.into())).collect()
}

fn write_batch(all: Vec<(PathBuf, String)>) {
    write_lines("batch.txt", all.into_iter().map(|(p, link)| format!("{}\t{link}", p.display())));
}

pub fn batch_links() -> Vec<String> {
    batch().into_iter().map(|b| b.1).filter(|link| !link.is_empty()).collect()
}

pub fn add_to_batch(clip: &Path, link: &str) {
    write_batch(batched(batch(), &current(clip), link));
}

/// Drop the first `count` clips: one may have been added while the user was asked.
pub fn clear_batch(count: usize) {
    write_batch(batch().into_iter().skip(count).collect());
}

/// Renames since the start, oldest first, for clips that are still being sent.
static RENAMED: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

/// Where a clip is now, if it was renamed.
pub fn current(clip: &Path) -> PathBuf {
    let renamed = RENAMED.lock().unwrap_or_else(|e| e.into_inner());
    renamed.iter().fold(clip.to_path_buf(), |at, (from, to)| if at == *from { to.clone() } else { at })
}

/// A clip sent again keeps its place, and a failure never costs a link that works.
fn batched(mut all: Vec<(PathBuf, String)>, clip: &Path, link: &str) -> Vec<(PathBuf, String)> {
    match all.iter_mut().find(|b| b.0 == clip) {
        Some(_) if link.is_empty() => {}
        Some(b) => b.1 = link.to_string(),
        None => all.push((clip.to_path_buf(), link.to_string())),
    }
    all
}

/// Picture settings saved for a game: (resolution, rate, quality).
pub fn profile(exe: &str) -> Option<(usize, usize, usize)> {
    profile_in(&lines("profiles.txt"), exe)
}

fn profile_in(all: &[String], exe: &str) -> Option<(usize, usize, usize)> {
    all.iter().find_map(|l| {
        let (name, values) = l.split_once('=')?;
        if name != exe {
            return None;
        }
        let v: Vec<usize> = values.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        <[usize; 3]>::try_from(v).ok().map(|v| (v[0], v[1], v[2]))
    })
}

/// Keep a game's picture settings, newest first, and drop the oldest beyond 30.
pub fn set_profile(exe: &str, resolution: usize, rate: usize, quality: usize) {
    let key = format!("{exe}=");
    let mut kept: Vec<String> = lines("profiles.txt").into_iter().filter(|l| !l.starts_with(&key)).collect();
    kept.insert(0, format!("{key}{resolution},{rate},{quality}"));
    kept.truncate(30);
    write_lines("profiles.txt", kept);
}

/// Returns whether the clip is starred now.
pub fn toggle_star(clip: &Path) -> bool {
    let Some(name) = clip.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    let mut all = stars();
    let on = !all.remove(&name);
    if on {
        all.insert(name);
    }
    write_lines("stars.txt", all);
    on
}

/// Rename a clip, keeping its star and its place in the batch.
pub fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
    }
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let starred = stars().contains(&name(from));
    std::fs::rename(from, to)?;
    if starred {
        toggle_star(from);
        toggle_star(to);
    }
    RENAMED.lock().unwrap_or_else(|e| e.into_inner()).push((from.to_path_buf(), to.to_path_buf()));
    let mut all = batch();
    if let Some(b) = all.iter_mut().find(|b| b.0 == from) {
        b.0 = to.to_path_buf();
        write_batch(all);
    }
    Ok(())
}

/// Copy a clip into the backup folder, if one is set. Existing copies are left alone.
pub fn back_up(clip: &Path) -> std::io::Result<()> {
    let (Some(to), Some(name)) = (folder(Folder::Backup), clip.file_name()) else { return Ok(()) };
    let target = to.join(name);
    if !target.exists() {
        std::fs::create_dir_all(&to)?;
        std::fs::copy(clip, target)?;
    }
    Ok(())
}

/// Which clips to remove to get under `limit`: the oldest first, never a starred one and
/// never the newest. `clips` is newest first, as (starred, bytes).
pub fn over_limit(clips: &[(bool, u64)], limit: u64) -> Vec<usize> {
    let mut total: u64 = clips.iter().map(|c| c.1).sum();
    let mut out = Vec::new();
    for (i, &(starred, bytes)) in clips.iter().enumerate().skip(1).rev() {
        if total <= limit {
            break;
        }
        if !starred {
            out.push(i);
            total -= bytes;
        }
    }
    out
}

/// Send a file to the Recycle Bin.
pub fn recycle(path: &Path) -> bool {
    let mut from: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
    unsafe { SHFileOperationW(&mut op) == 0 }
}

/// Ask for a folder. None if cancelled.
pub fn pick_folder(owner: windows_sys::Win32::Foundation::HWND, title: &str) -> Option<PathBuf> {
    let title = wide(title);
    unsafe {
        let mut info: BROWSEINFOW = std::mem::zeroed();
        info.hwndOwner = owner;
        info.lpszTitle = title.as_ptr();
        info.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let item = SHBrowseForFolderW(&info);
        if item.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let ok = SHGetPathFromIDListW(item, path.as_mut_ptr()) != 0;
        windows_sys::Win32::System::Com::CoTaskMemFree(item.cast());
        let len = path.iter().position(|&c| c == 0).unwrap_or(0);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&path[..len])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oldest_unstarred_go_first_and_the_newest_stays() {
        // Newest first: newest, plain, starred, oldest.
        let clips = [(false, 50), (false, 30), (true, 20), (false, 10)];
        assert_eq!(over_limit(&clips, 200), Vec::<usize>::new());
        assert_eq!(over_limit(&clips, 100), [3]);
        assert_eq!(over_limit(&clips, 0), [3, 1]);
    }

    #[test]
    fn a_batch_grows_and_keeps_its_links() {
        let (a, b) = (Path::new("a.mp4"), Path::new("b.mp4"));
        let all = batched(batched(Vec::new(), a, "link a"), b, "");
        assert_eq!(all, [(a.into(), "link a".into()), (b.into(), String::new())]);
        let all = batched(batched(all, a, ""), b, "link b");
        assert_eq!(all, [(a.into(), "link a".into()), (b.into(), "link b".into())]);
    }

    #[test]
    fn a_renamed_clip_is_found_again() {
        let root = std::env::temp_dir().join(format!("screenrust-rename-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let [a, b, c] = ["a.mp4", "b.mp4", "c.mp4"].map(|n| root.join(n));
        std::fs::write(&a, "clip").unwrap();
        rename(&a, &b).unwrap();
        rename(&b, &c).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(current(&a), c);
        assert_eq!(current(&root), root);
    }

    #[test]
    fn a_games_profile_is_found_by_its_exe_name() {
        let all = ["robloxplayerbeta=3,2,0".to_string(), "minecraft=2,1,1".to_string()];
        assert_eq!(profile_in(&all, "minecraft"), Some((2, 1, 1)));
        assert_eq!(profile_in(&all, "robloxplayerbeta"), Some((3, 2, 0)));
        assert_eq!(profile_in(&all, "portal2"), None);
    }

    #[test]
    fn json_values_are_read_without_a_parser() {
        assert_eq!(json_value(r#"{"id":"abc123","name":"clip.mp4"}"#, "id"), Some("abc123".into()));
        assert_eq!(
            json_value(r#"{"attachments":[{"url":"https://cdn.discordapp.com/x.mp4"}]}"#, "url"),
            Some("https://cdn.discordapp.com/x.mp4".into())
        );
        assert_eq!(json_value("nope", "id"), None);
    }

    #[test]
    fn game_names_become_safe_file_prefixes() {
        assert_eq!(label("Portal 2: \"Test\" - Chamber?"), "Portal 2 Test Chamber");
        assert_eq!(label(&"x".repeat(60)).len(), 28);
        assert_eq!(split_name("Roblox - Clip_2026"), (Some("Roblox"), "Clip_2026"));
        assert_eq!(split_name("Clip_2026"), (None, "Clip_2026"));
    }

    #[test]
    fn a_played_game_moves_to_the_front_of_the_usual_list() {
        let all = vec!["robloxplayerbeta".to_string(), "minecraft".to_string()];
        assert_eq!(remembered(all.clone(), "minecraft"), ["minecraft", "robloxplayerbeta"]);
        assert_eq!(remembered(all, "portal2"), ["portal2", "robloxplayerbeta", "minecraft"]);
    }

    #[test]
    fn moving_takes_only_our_files_and_never_overwrites() {
        let root = std::env::temp_dir().join(format!("screenrust-move-{}", std::process::id()));
        let to = root.join("new");
        std::fs::create_dir_all(&to).unwrap();
        for (name, text) in [("Snip_a.png", "a"), ("Snip_b.png", "old b"), ("holiday.png", "h")] {
            std::fs::write(root.join(name), text).unwrap();
        }
        std::fs::write(to.join("Snip_b.png"), "new b").unwrap();
        move_matching(&root, &to, |n| n.starts_with("Snip_"));
        assert!(to.join("Snip_a.png").exists() && !root.join("Snip_a.png").exists());
        assert!(root.join("holiday.png").exists() && root.join("Snip_b.png").exists());
        assert_eq!(std::fs::read_to_string(to.join("Snip_b.png")).unwrap(), "new b");
        std::fs::remove_dir_all(root).unwrap();
    }
}
