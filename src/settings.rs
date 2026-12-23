//! Preferences, kept in %APPDATA%\ScreenRust\settings.txt, and "Start with Windows".
use crate::{gfx::wide, hotkey};
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::*;

pub const MODES: [&str; 4] = ["Rectangle", "Free-form", "Window", "Full screen"];
pub const RECT_MODE: usize = 0;
pub const FREE_MODE: usize = 1;
pub const WINDOW_MODE: usize = 2;
pub const FULL_MODE: usize = 3;
pub const DELAYS: [usize; 7] = [0, 1, 2, 3, 4, 5, 10]; // seconds

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub mode: usize,
    pub delay: usize, // seconds
    pub key: hotkey::Combo,
    pub copy: bool,
    pub save: bool,
    pub ask: bool,     // ask to save unsaved snips
    pub outline: bool, // frame every new snip
    pub outline_color: usize,
    pub notify: bool, // after a shortcut snip: notification instead of the window
    pub tray: bool,   // closing keeps the shortcut alive in the tray
    pub video: bool,  // the Video page is showing
    pub replay: bool, // keep the last moments ready to save
    pub length: usize, // index into video::CLIP_LENGTHS
    pub resolution: usize,
    pub rate: usize,
    pub monitor: u32,
    pub limit_gb: usize, // warn when videos pass this
    pub autoclean: bool,
    pub autostart: bool, // replay on while a fullscreen game runs
    pub follow_game: bool, // record the game's window instead of the screen
    pub app_sound: bool,   // only the recorded window's sound
    pub clip_sound: bool,  // beep when a clip is saved
    pub talk: bool,        // push-to-talk
    pub talk_key: hotkey::Combo,
    pub mute_key: hotkey::Combo,
    pub game_volume: u32, // percent
    pub mic_volume: u32,
    pub exact: bool, // clips begin exactly the chosen length ago, not at the keyframe before
    pub interface: u32, // size of text and buttons, percent of the Windows size
    pub window: [i32; 4], // last position and size; zero width means never saved
    pub maximized: bool,
    pub favor_recording: bool,
    pub badge: usize,  // the "last clip" timer: 0 off, 1 full, 2 dim
    pub capture_border: bool, // Windows 11: the yellow border Windows draws around a captured window
    pub cut_window: bool, // Windows 10: no border, by cutting the window out of the screen
    pub sound: bool,
    pub mic: bool,
    pub clip_key: hotkey::Combo,
    pub record_key: hotkey::Combo,
    pub codec: usize,   // index into video::CODECS
    pub quality: usize, // index into video::QUALITY
    pub separate_mic: bool, // the microphone as its own audio track
    pub auto_update: bool,  // check GitHub for a newer version
    pub countdown: bool,    // wait 3 seconds before a manual recording
    pub auto_send: bool,      // every new clip goes to the Discord webhook
    pub batch_clip: bool,     // each sent clip puts all the batch's links on the clipboard
    pub webhook_limit: usize, // index into video::WEBHOOK_LIMITS
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings {
            mode: RECT_MODE, delay: 0, key: hotkey::DEFAULT, copy: true, save: true,
            ask: true, outline: false, outline_color: 0, notify: false, tray: false,
            video: false, replay: false, length: 1, resolution: 2, rate: 2, monitor: 0, limit_gb: 50, autoclean: false, autostart: false,
            follow_game: true, app_sound: false, clip_sound: true, talk: false,
            talk_key: [0x56, 0, 0, 0, 0, 0],    // V
            mute_key: [0x11, 0x78, 0, 0, 0, 0], // Ctrl+F9
            game_volume: 100, mic_volume: 100,
            exact: true, interface: 100, window: [0; 4], maximized: false, favor_recording: false, badge: 1, capture_border: false, cut_window: false, sound: true, mic: false,
            clip_key: [0x77, 0, 0, 0, 0, 0],      // F8
            record_key: [0x11, 0x77, 0, 0, 0, 0], // Ctrl+F8
            codec: 0, quality: 0, separate_mic: false, auto_update: true, countdown: true,
            auto_send: false, batch_clip: true, webhook_limit: 0,
        };
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let n: usize = v.trim().parse().unwrap_or(0);
            match k {
                "key" => read_combo(v, &mut s.key),
                "clip_key" => read_combo(v, &mut s.clip_key),
                "record_key" => read_combo(v, &mut s.record_key),
                "video" => s.video = n != 0,
                "replay" => s.replay = n != 0,
                "length" if n < crate::video::CLIP_LENGTHS.len() => s.length = n,
                // One past the list means the screen's own.
                "resolution" if n <= crate::record::RESOLUTIONS.len() => s.resolution = n,
                "rate" if n <= crate::record::RATES.len() => s.rate = n,
                "monitor" if n < 8 => s.monitor = n as u32,
                "limit_gb" if n > 0 && n <= 2000 => s.limit_gb = n,
                "autoclean" => s.autoclean = n != 0,
                "autostart" => s.autostart = n != 0,
                "follow_game" => s.follow_game = n != 0,
                "app_sound" => s.app_sound = n != 0,
                "clip_sound" => s.clip_sound = n != 0,
                "talk" => s.talk = n != 0,
                "talk_key" => read_combo(v, &mut s.talk_key),
                "mute_key" => read_combo(v, &mut s.mute_key),
                "game_volume" if n <= 200 => s.game_volume = n as u32,
                "mic_volume" if n <= 200 => s.mic_volume = n as u32,
                "exact" => s.exact = n != 0,
                "interface" if (75..=175).contains(&n) => s.interface = n as u32,
                "maximized" => s.maximized = n != 0,
                "favor_recording" => s.favor_recording = n != 0,
                "badge" => s.badge = n.min(2),
                "capture_border" => s.capture_border = n != 0,
                "cut_window" => s.cut_window = n != 0,
                "window" => {
                    let parts: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                    if let Ok(all) = <[i32; 4]>::try_from(parts)
                        && all[2] > 0
                        && all[3] > 0
                    {
                        s.window = all;
                    }
                }
                "sound" => s.sound = n != 0,
                "mic" => s.mic = n != 0,
                "codec" if n < crate::video::CODECS.len() => s.codec = n,
                "quality" if n < crate::video::QUALITY.len() => s.quality = n,
                "separate_mic" => s.separate_mic = n != 0,
                "auto_update" => s.auto_update = n != 0,
                "countdown" => s.countdown = n != 0,
                "auto_send" => s.auto_send = n != 0,
                "batch_clip" => s.batch_clip = n != 0,
                "webhook_limit" if n < crate::video::WEBHOOK_LIMITS.len() => s.webhook_limit = n,
                "mode" if n <= FULL_MODE => s.mode = n,
                "delay" if DELAYS.contains(&n) => s.delay = n,
                "copy" => s.copy = n != 0,
                "save" => s.save = n != 0,
                "ask" => s.ask = n != 0,
                "outline" => s.outline = n != 0,
                "outline_color" if n < crate::doc::COLORS.len() => s.outline_color = n,
                "notify" => s.notify = n != 0,
                "tray" => s.tray = n != 0,
                _ => {}
            }
        }
        s
    }

    pub fn text(&self) -> String {
        let list = |c: hotkey::Combo| c.iter().filter(|&&k| k != 0).map(u8::to_string).collect::<Vec<_>>().join(",");
        format!(
            "video={}\nreplay={}\nlength={}\nresolution={}\nrate={}\nsound={}\nmic={}\nclip_key={}\nrecord_key={}\ncodec={}\nquality={}\n",
            self.video as u8, self.replay as u8, self.length, self.resolution, self.rate, self.sound as u8, self.mic as u8,
            list(self.clip_key), list(self.record_key), self.codec, self.quality
        ) + &format!(
            "favor_recording={}\nbadge={}\ncapture_border={}\ncut_window={}\n",
            self.favor_recording as u8, self.badge, self.capture_border as u8, self.cut_window as u8
        ) + &format!(
            "exact={}\ninterface={}\nmaximized={}\nwindow={},{},{},{}\n",
            self.exact as u8, self.interface, self.maximized as u8,
            self.window[0], self.window[1], self.window[2], self.window[3]
        ) + &format!(
            "follow_game={}\napp_sound={}\nclip_sound={}\ntalk={}\ntalk_key={}\nmute_key={}\ngame_volume={}\nmic_volume={}\n",
            self.follow_game as u8, self.app_sound as u8, self.clip_sound as u8, self.talk as u8,
            list(self.talk_key), list(self.mute_key), self.game_volume, self.mic_volume
        ) + &format!(
            "monitor={}\nlimit_gb={}\nautoclean={}\nautostart={}\n",
            self.monitor, self.limit_gb, self.autoclean as u8, self.autostart as u8
        ) + &format!(
            "mode={}\ndelay={}\ncopy={}\nsave={}\nkey={}\nask={}\noutline={}\noutline_color={}\nnotify={}\ntray={}\nseparate_mic={}\nauto_update={}\ncountdown={}\n",
            self.mode, self.delay, self.copy as u8, self.save as u8, list(self.key), self.ask as u8,
            self.outline as u8, self.outline_color, self.notify as u8, self.tray as u8, self.separate_mic as u8,
            self.auto_update as u8, self.countdown as u8
        ) + &format!(
            "auto_send={}\nbatch_clip={}\nwebhook_limit={}\n",
            self.auto_send as u8, self.batch_clip as u8, self.webhook_limit
        )
    }

    fn file() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ScreenRust").join("settings.txt")
    }

    pub fn load() -> Settings {
        Self::parse(&std::fs::read_to_string(Self::file()).unwrap_or_default())
    }

    pub fn store(&self) {
        let path = Self::file();
        // Losing a preference is harmless, so errors are ignored.
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let _ = std::fs::write(path, self.text());
    }
}

fn read_combo(value: &str, combo: &mut hotkey::Combo) {
    let keys: Vec<u8> = value.split(',').filter_map(|k| k.trim().parse().ok()).collect();
    if (1..=6).contains(&keys.len()) && !keys.contains(&0) {
        *combo = hotkey::Combo::default();
        combo[..keys.len()].copy_from_slice(&keys);
        combo[..keys.len()].sort_unstable();
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn starts_with_windows() -> bool {
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide("ScreenRust").as_ptr(), RRF_RT_REG_SZ,
            null_mut(), null_mut(), null_mut(),
        ) == 0
    }
}

/// Add or remove the per-user startup entry. Returns false if the registry refused.
pub fn set_start_with_windows(on: bool) -> bool {
    let (key, name) = (wide(RUN_KEY), wide("ScreenRust"));
    unsafe {
        if !on {
            return RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) == 0;
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        // "--tray" starts hidden, ready for the shortcut.
        let command = wide(&format!("\"{}\" --tray", exe.display()));
        RegSetKeyValueW(
            HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ,
            command.as_ptr().cast(), (command.len() * 2) as u32,
        ) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bad_input() {
        let s = Settings {
            mode: 2, delay: 10, key: [0x10, 0x7C, 0, 0, 0, 0], copy: false, save: true,
            ask: false, outline: true, outline_color: 3, notify: true, tray: true,
            video: true, replay: true, length: 4, resolution: 3, rate: 1, monitor: 1, limit_gb: 200, autoclean: true, autostart: true,
            follow_game: true, app_sound: true, clip_sound: false, talk: true,
            talk_key: [0x42, 0, 0, 0, 0, 0], mute_key: [0x7A, 0, 0, 0, 0, 0], game_volume: 50, mic_volume: 200,
            exact: false, interface: 150, window: [-8, 40, 900, 600], maximized: true, favor_recording: true, badge: 2, capture_border: true, cut_window: true, sound: false, mic: true,
            clip_key: [0x78, 0, 0, 0, 0, 0], record_key: [0x10, 0x78, 0, 0, 0, 0],
            codec: 1, quality: 2, separate_mic: true, auto_update: false, countdown: false,
            auto_send: true, batch_clip: false, webhook_limit: 2,
        };
        assert_eq!(Settings::parse(&s.text()), s);
        let native = Settings { resolution: crate::record::RESOLUTIONS.len(), rate: crate::record::RATES.len(), ..s };
        assert_eq!(Settings::parse(&native.text()), native);
        assert_eq!(Settings::parse("mode=99\ndelay=7\noutline_color=50\njunk"), Settings::parse(""));
    }
}
