# ScreenRust

Windows screenshot and clip tool in Rust (edition 2024, `windows-sys` + `windows` crates). One exe, no ffmpeg, no injection.

- Build: `.\build.ps1` — needs the `stable-x86_64-pc-windows-gnu` toolchain and Python for `tools\set_icon.py`. Output: `ScreenRust15.exe`.
- Fast check: `cargo check`.
- Code lives in `src/`; `tools/` holds the icon scripts. `v*-backup` folders are old versions — do not edit them.
- This repo has no Roblox, Lua, or Victim-Hub files. Do not add them.
