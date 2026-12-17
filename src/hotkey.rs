//! The global screenshot shortcut: any key, or any set of keys held together.
//! RegisterHotKey only allows modifiers plus one key, so this uses a keyboard hook.
//! The hook only compares held keys with the binding; nothing is logged or stored.
use std::{cell::RefCell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::Input::KeyboardAndMouse::*,
    UI::WindowsAndMessaging::*,
};

/// Virtual-key codes, sorted, zero-padded.
pub type Combo = [u8; 6];

/// Ctrl+PrintScreen, as in Snipping Tool.
pub const DEFAULT: Combo = [0x11, 0x2C, 0, 0, 0, 0];

/// Posted to the window when recording ends.
pub const WM_RECORDED: u32 = WM_APP + 1;

#[derive(Debug, PartialEq)]
pub enum Action {
    Pass,
    Swallow,
    Fire(usize),
    /// Recording finished; None means it was cancelled.
    Recorded(Option<Combo>),
}

#[derive(Default)]
struct Keys {
    bound: [Combo; 4], // snip, save clip, record, mute mic
    held: Vec<u8>,
    recording: bool,
    recorded: Vec<u8>,
    fired: Option<u8>,
}

/// Left and right Ctrl, Shift, Alt and Win count as the same key.
fn generic(vk: u8) -> u8 {
    match vk {
        0xA0 | 0xA1 => 0x10,
        0xA2 | 0xA3 => 0x11,
        0xA4 | 0xA5 => 0x12,
        0x5C => 0x5B,
        _ => vk,
    }
}

fn combo(keys: &[u8]) -> Combo {
    let mut sorted = keys.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = Combo::default();
    for (slot, key) in out.iter_mut().zip(sorted) {
        *slot = key;
    }
    out
}

fn is_modifier(vk: u8) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B)
}

/// The key just pressed completes `bound`. Keys held for other reasons (movement keys in a
/// game) do not matter, but an extra Ctrl, Alt, Shift or Win makes it a different shortcut.
fn matches(bound: &Combo, held: &[u8], pressed: u8) -> bool {
    let keys = || bound.iter().copied().filter(|&k| k != 0);
    keys().next().is_some()
        && keys().any(|k| k == pressed)
        && keys().all(|k| held.contains(&k))
        && held.iter().all(|&h| !is_modifier(h) || keys().any(|k| k == h))
}

impl Keys {
    fn on_key(&mut self, vk: u8, down: bool) -> Action {
        let vk = generic(vk);
        if down {
            if !self.held.contains(&vk) {
                self.held.push(vk);
            }
        } else {
            self.held.retain(|&k| k != vk);
        }

        if self.recording {
            return match (down, vk) {
                (true, 0x1B) => {
                    self.recording = false;
                    Action::Recorded(None)
                }
                (true, _) => {
                    if !self.recorded.contains(&vk) && self.recorded.len() < 6 {
                        self.recorded.push(vk);
                    }
                    Action::Swallow
                }
                // The first release ends the combo. Releases of older keys are ignored.
                (false, _) if self.recorded.contains(&vk) => {
                    self.recording = false;
                    Action::Recorded(Some(combo(&self.recorded)))
                }
                _ => Action::Pass,
            };
        }

        if self.fired == Some(vk) {
            if !down {
                self.fired = None;
            }
            return Action::Swallow; // auto-repeat and release of the key that fired
        }
        if down {
            // The most specific binding wins, so Ctrl+F8 is not also F8.
            let best = (0..self.bound.len())
                .filter(|&i| matches(&self.bound[i], &self.held, vk))
                .max_by_key(|&i| self.bound[i].iter().filter(|&&k| k != 0).count());
            if let Some(i) = best {
                self.fired = Some(vk);
                return Action::Fire(i);
            }
        }
        Action::Pass
    }
}

pub fn name(c: Combo) -> String {
    // Modifiers first, the way shortcuts are normally written.
    let order = |k: u8| match k {
        0x11 => 0,
        0x12 => 1,
        0x10 => 2,
        0x5B => 3,
        _ => 4,
    };
    let mut keys: Vec<u8> = c.into_iter().filter(|&k| k != 0).collect();
    keys.sort_by_key(|&k| (order(k), k));
    keys.into_iter().map(key_name).collect::<Vec<_>>().join("+")
}

fn key_name(vk: u8) -> String {
    match vk {
        0x11 => "Ctrl".into(),
        0x12 => "Alt".into(),
        0x10 => "Shift".into(),
        0x5B => "Win".into(),
        0x2C => "PrtScn".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        b'0'..=b'9' | b'A'..=b'Z' => (vk as char).to_string(),
        _ => unsafe {
            let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX);
            let extended = u32::from(scan >> 8 != 0);
            let mut text = [0u16; 32];
            let lp = ((scan & 0xFF) << 16 | extended << 24) as i32;
            let len = GetKeyNameTextW(lp, text.as_mut_ptr(), text.len() as i32).max(0);
            if len == 0 {
                format!("Key {vk}")
            } else {
                String::from_utf16_lossy(&text[..len as usize])
            }
        },
    }
}

thread_local! {
    static KEYS: RefCell<Keys> = RefCell::default();
    static TARGET: std::cell::Cell<HWND> = const { std::cell::Cell::new(null_mut()) };
}

/// Install the hook on this thread. `target` gets WM_HOTKEY and WM_RECORDED.
pub fn install(target: HWND, snip: Combo) -> bool {
    TARGET.set(target);
    bind(0, snip);
    unsafe { !SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0).is_null() }
}

pub fn bind(which: usize, bound: Combo) {
    KEYS.with_borrow_mut(|k| k.bound[which] = bound);
}

pub fn record(on: bool) {
    KEYS.with_borrow_mut(|k| {
        k.recording = on;
        k.recorded.clear();
    });
}

pub fn recording() -> bool {
    KEYS.with_borrow(|k| k.recording)
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let event = &*(lp as *const KBDLLHOOKSTRUCT);
            let vk = event.vkCode as u8;
            let down = event.flags & LLKHF_UP == 0;
            let action = KEYS.with_borrow_mut(|k| {
                // A release can be missed (lock screen, UAC prompt), so drop keys that are up.
                // Not while recording: swallowed keys never register as down.
                if !k.recording && k.fired.is_none() {
                    k.held.retain(|&h| h == generic(vk) || GetAsyncKeyState(h as i32) < 0 || (h == 0x5B && GetAsyncKeyState(0x5C) < 0));
                }
                // 0xFF is the dummy key sent below.
                if vk == 0xFF { Action::Pass } else { k.on_key(vk, down) }
            });
            match action {
                Action::Pass => {}
                Action::Swallow => return 1,
                Action::Fire(which) => {
                    // Stops the Start menu opening when a Win combo swallowed its last key.
                    if GetAsyncKeyState(0x5B) < 0 || GetAsyncKeyState(0x5C) < 0 {
                        keybd_event(0xFF, 0, 0, 0);
                        keybd_event(0xFF, 0, KEYEVENTF_KEYUP, 0);
                    }
                    PostMessageW(TARGET.get(), WM_HOTKEY, which, 0);
                    return 1;
                }
                Action::Recorded(c) => {
                    // 0 in wParam means cancelled; the combo travels in lParam.
                    let mut bytes = [0u8; 8];
                    bytes[..6].copy_from_slice(&c.unwrap_or_default());
                    PostMessageW(TARGET.get(), WM_RECORDED, c.is_some() as usize, i64::from_le_bytes(bytes) as isize);
                    if down {
                        return 1;
                    }
                }
            }
        }
        CallNextHookEx(null_mut(), code, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bound: &[u8]) -> Keys {
        Keys { bound: [combo(bound), combo(&[0x77]), Combo::default(), Combo::default()], ..Default::default() }
    }

    #[test]
    fn fires_once_on_exactly_the_bound_keys() {
        let mut k = keys(&[0x11, b'J', b'K']);
        assert_eq!(k.on_key(0xA3, true), Action::Pass); // right Ctrl counts
        assert_eq!(k.on_key(b'K', true), Action::Pass);
        assert_eq!(k.on_key(b'J', true), Action::Fire(0));
        assert_eq!(k.on_key(b'J', true), Action::Swallow); // auto-repeat
        assert_eq!(k.on_key(b'J', false), Action::Swallow);
        assert_eq!(k.on_key(b'J', true), Action::Fire(0)); // tap again
        k.on_key(b'J', false);
        k.on_key(b'K', false);
        k.on_key(0x11, false);
        assert_eq!(k.on_key(0x77, true), Action::Fire(1)); // the second binding
        // Movement keys held in a game must not block a shortcut, even a single key.
        let mut game = Keys { bound: [combo(&[0x77]), Combo::default(), Combo::default(), Combo::default()], ..Default::default() };
        game.on_key(b'W', true);
        game.on_key(b'D', true);
        assert_eq!(game.on_key(0x77, true), Action::Fire(0));
        game.on_key(0x77, false);
        // ...but F8 is not Ctrl+F8: an extra modifier is a different shortcut.
        let mut chord = Keys { bound: [combo(&[0x77]), Combo::default(), combo(&[0x11, 0x77]), Combo::default()], ..Default::default() };
        chord.on_key(0x11, true);
        assert_eq!(chord.on_key(0x77, true), Action::Fire(2));
        // An extra modifier makes it a different shortcut.
        let mut k = keys(&[0x11, b'S']);
        k.on_key(0x10, true);
        k.on_key(0x11, true);
        assert_eq!(k.on_key(b'S', true), Action::Pass);
    }

    #[test]
    fn recording_takes_any_combo_and_escape_cancels() {
        let mut k = keys(&[0x2C]);
        k.recording = true;
        k.on_key(0xA0, true);
        k.on_key(0x7C, true);
        assert_eq!(k.on_key(0x7C, false), Action::Recorded(Some(combo(&[0x10, 0x7C]))));
        k.held.clear();
        k.recording = true;
        k.recorded.clear();
        assert_eq!(k.on_key(0x1B, true), Action::Recorded(None));
        assert_eq!(name(combo(&[b'A', 0x10, 0x11])), "Ctrl+Shift+A");
    }
}
