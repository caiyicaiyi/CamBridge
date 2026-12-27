# CamBridge Architectural Decision Records (DECISIONS.md)

## ADR-001: Pure-Rust Dependency Policy on `x86_64-pc-windows-gnullvm` (Bundled `ld.lld`)
- **Date**: 2026-12-27
- **Context**: Environment inspection confirmed Rust `1.100.1` (Edition 2024) is installed with no standalone `gcc`, `clang`, or MSVC `cl.exe` compiler on PATH. Modern Windows crates (`windows-sys`, `clap`, `eframe`, `tray-icon`) use `#[link(kind = "raw-dylib")]`, which requires GNU `dlltool`+`as` on `x86_64-pc-windows-gnu`, whereas `x86_64-pc-windows-gnullvm` generates COFF import libraries natively inside LLVM and links cleanly with rustup's bundled `ld.lld.exe` + `rust-mingw`.
- **Decision**: Configure `.cargo/config.toml` to default to `x86_64-pc-windows-gnullvm` with rustup's bundled `ld.lld.exe` and keep all Rust workspace dependencies strictly pure Rust (zero C/C++ build-script crates such as `ffmpeg-sys-next` or `openh264-sys`).
- **Consequences**: Fast, reproducible, self-contained builds for all pure-Rust Windows crates (including `windows-sys`, `eframe`, `tray-icon`) with zero external C toolchain setup.

## ADR-002: H.264 Decoding via Low-Latency External FFmpeg Pipe (`FfmpegPipeDecoder`)
- **Date**: 2026-12-27
- **Context**: We need reliable 1080p@30fps H.264 -> NV12 decoding with low latency and zero C compilation overhead, while keeping the CamBridge binary free of GPL static linking.
- **Decision**: Define a clean `VideoDecoder` trait in `cambridge-core`, with `FfmpegPipeDecoder` in `cambridge-scrcpy` as the primary implementation (`ffmpeg -hide_banner -loglevel error -fflags nobuffer -flags low_delay -probesize 32 -analyzeduration 0 -f h264 -i pipe:0 -f rawvideo -pix_fmt nv12 pipe:1`).
- **Rationale**:
  - Outputs NV12 directly (matching OBS Virtual Camera's native format with zero extra colorspace conversion).
  - Handles arbitrary H.264 profiles/levels emitted by Android MediaCodec.
  - Because scrcpy v5.2 delivers explicit 12-byte session packets on resolution changes, the capture pipeline cleanly reinitializes the decoder when `(width, height)` changes.
  - Running `ffmpeg.exe` as a separate process preserves license isolation (CamBridge itself is MIT/Apache-2.0).
  - Modular trait allows adding a pure-Rust Windows Media Foundation (`IMFTransform`) hardware decoder backend in P2 without changing callers.

## ADR-003: Native Rust OBS Virtual Camera Producer (`OBSVirtualCamVideo` SHM)
- **Date**: 2026-12-27
- **Context**: OBS Studio 33.0.3 (`obs-virtualcam-module64.dll` and `32.dll`) is already installed and verified working in FFplay and Tencent Meeting.
- **Decision**: Implement OBS 33.0.3's `shared-memory-queue.c` producer protocol natively in Rust (`cambridge-vcam`) using `windows-sys` (`CreateFileMappingW`, `OpenFileMappingW`, `MapViewOfFile`, `QueryPerformanceCounter`), strictly verifying `#[repr(C)]` layout (`size_of::<QueueHeader>() == 80`) and offsets via compile-time/unit assertions.
- **Rationale**: Zero OBS Studio runtime dependency, zero window capture, zero kernel driver development, and no modification to existing OBS config files.

## ADR-004: scrcpy v5.2 Direct Protocol Client (Headless)
- **Date**: 2026-12-27
- **Context**: The host has `scrcpy 5.2` installed. Inspecting upstream `Genymobile/scrcpy@v5.2` revealed that v5.2 uses `send_stream_meta` and 12-byte **session packets** (MSB `0x80`) for video dimensions instead of the legacy 8-byte width/height block.
- **Decision**: Implement a clean, modular scrcpy v5.2 client (`cambridge-scrcpy`) that pushes and runs `scrcpy-server` directly via `adb` with `video_source=camera`, `audio=false`, `control=false`, preferring `adb reverse` (falling back to `adb forward` with dummy byte handling), and NEVER invoking `scrcpy.exe` GUI windows or `adb kill-server`.

## ADR-005: Desktop UI & Single-Instance Control
- **Date**: 2026-12-27
- **Context**: Requirements specify a lightweight native Windows 11 Fluent-style Chinese GUI (~850x540), system tray background operation, zero Electron/WebView, and CLI control (`--start`, `--stop`, `--tray`, `--list-devices`, `--list-cameras`, `--diagnose`) with single-instance IPC.
- **Decision**: Use `eframe`/`egui` (glow renderer, pure Rust), `tray-icon` for Windows notification area tray, Windows system CJK fonts (`msyh.ttc` / `simhei.ttf` loaded at runtime), and a Windows Named Pipe (`\\.\pipe\CamBridge-IPC-v1`) + mutex for single-instance enforcement and CLI-to-daemon commands.

## ADR-006: License Selection
- **Date**: 2026-12-27
- **Decision**: Dual-license / **MIT** license for CamBridge. All Rust crate dependencies are MIT / Apache-2.0 / BSD / Zlib / ISC compatible. External tools (`adb`, `scrcpy-server` Apache-2.0, `ffmpeg` GPL/LGPL, `OBS Virtual Camera` GPL-2.0) are invoked only across OS process or IPC/DirectShow boundaries and are not statically linked into CamBridge.

## ADR-007: Low-RAM On-Demand GUI Process & Quiet Decode Defaults
- **Date**: 2026-12-27
- **Context**: Live profiling on Intel i9-13900HX + RTX 4050 Laptop showed:
  - Pure Rust headless streaming uses only **5.62 MB** private RAM and **1.6%** of one CPU core.
  - Hosting `eframe` (OpenGL) inside the persistent tray process mapped `nvoglv64.dll` (~41 MB) + `nvgpucomp64.dll` + `msyh.ttc` (~19 MB), raising private RAM to **110 MB**.
  - Enabling FFmpeg `-hwaccel d3d11va` woke the RTX 4050 from **2.5 W (`P8`)** to **11.3 W (`P5`)**, whereas bounded software decode (`-threads 2`) kept the dGPU asleep at **2.5 W** without waking all P-cores.
- **Decision**:
  1. Run the persistent tray host as a pure-Win32 message loop (`cambridge.exe` / `--tray`, zero OpenGL/eframe/font loading) and spawn `cambridge.exe --ui-window` strictly on demand; closing the window to tray terminates the UI child so Windows immediately frees ~100 MB of GPU driver and font memory.
  2. Default FFmpeg to `-threads 2` quiet software decode with opt-in `hardware_decode` (`-hwaccel d3d11va` with automatic fallback), reuse NV12 frame buffers via `Nv12BufferPool`, downscale preview to `<= 640x360 @ 15fps` over dedicated preview SHM, and suspend periodic `adb devices -l` polling while actively streaming.
