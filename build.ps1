# Builds the release exe and gives it its icon.
Set-Location $PSScriptRoot
# Keeps the Windows user name out of the exe: Rust writes source paths into it.
cargo build --release --target-dir target\v15 --config "build.rustflags=['--remap-path-prefix=$env:USERPROFILE=~']"
if (-not $?) { exit 1 }
python tools\set_icon.py target\v15\release\screenrust.exe
if (-not $?) { exit 1 }
Copy-Item target\v15\release\screenrust.exe ScreenRust15.exe
