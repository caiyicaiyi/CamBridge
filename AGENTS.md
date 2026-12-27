# CamBridge Multi-Agent Engineering Guide (`AGENTS.md`)

## Project Mission
CamBridge is a native Windows x64 Rust desktop application that bridges an Android phone's Camera2 video feed over USB (`scrcpy-server` 5.2 -> ADB tunnel -> Rust demuxer -> H.264 decode -> NV12 processing) directly into the already-installed **OBS Virtual Camera** (OBS Studio 33.x DirectShow shared memory queue `OBSVirtualCamVideo`) — with **no OBS Studio UI**, **no scrcpy GUI window**, and uninterrupted background capture when minimized to the system tray.

## Environment & Toolchain Constraints (CRITICAL)
- **OS**: Windows 11 x64 (Rust 1.100.1, Edition 2024).
- **Target & Linker (pre-configured in `.cargo/config.toml`)**: Builds default to `x86_64-pc-windows-gnullvm` using rustup's bundled `ld.lld.exe` (`-C linker-flavor=ld -C link-self-contained=yes`), which supports `raw-dylib` (`windows-sys`, `eframe`, `tray-icon`) cleanly without external MSVC or MinGW.
- **No C/C++ compiler on PATH**: Do **NOT** add crates requiring a C/C++ compiler (`cc`, `bindgen`, `ffmpeg-sys-next`, `openh264-sys`, etc.). All Rust crates MUST be pure Rust!
- **External runtime binaries (already installed, dynamically discovered)**:
  - `adb.exe` (PATH / `D:\Scoop\apps\adb\current\platform-tools\adb.exe`)
  - `scrcpy-server` (alongside `scrcpy.exe` in PATH / `D:\Scoop\apps\scrcpy\current\scrcpy-server`, version `5.2`)
  - `ffmpeg.exe` (PATH / `D:\Scoop\apps\ffmpeg\current\bin\ffmpeg.exe`, version `9.1`)
  - OBS Virtual Camera DirectShow filter (`CLSID\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}`, OBS Studio `33.0.3`)

## Strict Operational Rules
1. **Never** run `adb kill-server` (it breaks unrelated ADB sessions). Only clean up tunnels/processes created by CamBridge (`adb -s <serial> reverse --remove ...` / `forward --remove ...` and killing CamBridge's child process).
2. **Never** modify or overwrite `%APPDATA%\obs-virtualcam.txt` or OBS Studio configuration files.
3. **Never** hardcode device serials, models, or camera specs. Enumerate dynamically via ADB and `scrcpy-server`.
4. **Never** save user camera frames to disk by default.
5. **Bounded queues only**: Video frame queues must drop oldest frames under backpressure so latency stays bounded and memory never grows unboundedly.
6. **File ownership**:
   - Coordinator exclusively owns: root `Cargo.toml`, `Cargo.lock`, `crates/cambridge-core/**`, `docs/**`, `AGENTS.md`, `README.md`, `THIRD_PARTY_NOTICES.md`.
   - Workers may ONLY edit files inside their assigned crate/directory unless explicitly authorized.
   - If a worker needs a new dependency in workspace `Cargo.toml` or a change to `cambridge-core`, message the coordinator via `orca orchestration ask` instead of editing shared files uncoordinatedly.
   - Workers must NEVER spawn recursive sub-workers.

## Verification Standard
Before reporting completion, every worker MUST run and report actual output of:
```powershell
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
```
And commit their work cleanly on their worktree branch with a clear commit message.

## Key Reference Documents
Read these before starting work to avoid redundant exploration:
- `docs/ARCHITECTURE.md` — Verified binary wire protocols (scrcpy 5.2 & OBS 33.0.3 SHM) and module contracts.
- `docs/DECISIONS.md` — Architectural Decision Records.
- `docs/STATUS.md` — Current project phase and active branches.
- `docs/TASKS.md` — Task breakdown and acceptance criteria.
