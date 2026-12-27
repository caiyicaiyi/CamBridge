# Contributing to CamBridge

Thank you for your interest in contributing to CamBridge!

## Development Prerequisites
- Windows 11 x64 (or Windows 10 x64)
- Rust stable toolchain (Edition 2024) with MSVC Build Tools (or `x86_64-pc-windows-gnullvm`, see `.cargo/config.gnullvm.example.toml`)
- Runtime tools for hardware testing: `adb`, `scrcpy 5.2` (`scrcpy-server`), and registered **OBS Virtual Camera** (OBS Studio 33.x)

## Guidelines
1. Keep all Rust crate dependencies pure Rust and permissively licensed (`MIT`, `Apache-2.0`, `BSD`, `ISC`, `Zlib`).
2. Never invoke `adb kill-server` or modify `%APPDATA%\obs-virtualcam.txt` / OBS Studio configuration files.
3. Never hardcode device serials, models, or camera specifications.
4. Keep video and audio queues strictly bounded (drop-oldest under backpressure).
5. Before opening a Pull Request, verify:
   ```powershell
   cargo fmt --check
   cargo clippy --all-targets --locked -- -D warnings
   cargo test --locked
   ```
