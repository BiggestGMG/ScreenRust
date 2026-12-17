# Builds the release exe and gives it its icon.
Set-Location $PSScriptRoot
cargo build --release --target-dir target\v15
if (-not $?) { exit 1 }
python tools\set_icon.py target\v15\release\screenrust.exe
if (-not $?) { exit 1 }
Copy-Item target\v15\release\screenrust.exe ScreenRust15.exe
