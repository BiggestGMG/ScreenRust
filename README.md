# ScreenRust

A fast screenshot and clip tool for Windows, written in Rust. One small exe, no ffmpeg, no game injection, no account.

**Screenshots**: rectangle, window, full screen and free-form snips with a delay, pen and highlighter markup, crop, copy to clipboard or save to `Pictures\ScreenRust`, and a keybindable shortcut.

**Video clips**: a replay buffer that keeps the last 15 s to a few minutes in RAM and saves an exact-length clip on a hotkey, plus manual recording. It captures a whole screen or a single window, with game sound and microphone, up to 1080p at 60 fps, using the graphics card's H.264 encoder.

**Library**: trim, cut parts out, compress to a size, star, rename, multi-select, and upload to Catbox, Litterbox or a Discord webhook. New clips can go to the webhook automatically, and their links collect in one batch to paste.

## Build

Needs Rust with the GNU toolchain on Windows (no Visual Studio required) and Python for the icon step.

```powershell
rustup override set stable-x86_64-pc-windows-gnu
.\build.ps1
```

This produces `ScreenRust<version>.exe` in the project folder.

## Notes

- Windows 10 2004 or newer. Window recording shows a yellow border on Windows 10, unless you turn on the option that trims the window out of the screen.
- Files go to `Pictures\ScreenRust\Screenshots` and a videos folder you can change in the app.

## License

MIT. See [LICENSE](LICENSE).
