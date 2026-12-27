# CamBridge Development Guide (`DEVELOPMENT.md`)

## Prerequisites
- Windows 11 x64
- Rust Stable (`1.100.1+`, Edition 2024, `x86_64-pc-windows-gnu` or `x86_64-pc-windows-msvc`)
- Runtime tools on PATH or Scoop default paths:
  - `adb` (`D:\Scoop\apps\adb\current\platform-tools\adb.exe`)
  - `scrcpy` 5.2 (`D:\Scoop\apps\scrcpy\current\scrcpy-server`)
  - `ffmpeg` (`ffmpeg.exe`)
  - OBS Virtual Camera registered via OBS Studio 33.x

## Common Commands
```powershell
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## PoC Commands
```powershell
# PoC A: Standalone virtual camera test pattern (ensure OBS Studio is closed)
cargo run -p cambridge-vcam --example vcam_poc -- --width 1920 --height 1080 --fps 30 --seconds 15

# Verify PoC A output with FFmpeg
ffmpeg -hide_banner -f dshow -i video="OBS Virtual Camera" -t 5 -f null -

# PoC B: Headless Android camera capture (ensure no other scrcpy holds camera 0)
cargo run -p cambridge-scrcpy --example capture_poc -- --camera-id 0 --width 1920 --height 1080 --fps 30 --seconds 10
```

## Multi-Agent Worktree Workflow
- Each feature worker runs in a dedicated Orca child Git worktree branched from `caiyi/CamBridge`.
- Coordinator merges validated branches back into `caiyi/CamBridge` after inspecting diffs and running tests.
