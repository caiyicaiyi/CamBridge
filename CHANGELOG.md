# Changelog

All notable changes to CamBridge are documented in this file.

## [0.3.0] - 2026-12-27

### Added
- **Phone Microphone Forwarding (scrcpy 5.2 Raw PCM → Windows WASAPI)**: Stream 48 kHz stereo 16-bit PCM directly from the Android microphone to any selected Windows audio endpoint (including speakers for monitoring or VB-CABLE Virtual Input for Tencent Meeting / browsers), with live gain (`0%~200%`) and mute controls.
- **Zero-Reconnect Live Camera2 Controls**: Control phone flashlight/torch and hardware zoom (`+` / `-` steps) live via the scrcpy v5.2 control channel without restarting the video stream.
- **Real-Time Exposure & Contrast Adjustment**: Fast 256-byte NV12 Y-plane LUT for live exposure (`-2.0 ~ +2.0 EV`) and contrast (`0.5 ~ 2.0`) tuning.
- **GitHub Open-Source Release Kit**: Portable build script (auto-detects MSVC or `gnullvm`), GitHub Actions CI & automated Tag Release workflows, Scoop manifest, and full publishing guide.

## [0.2.0] - 2026-12-27

### Changed
- **Native Windows Media Foundation H.264 Decoder**: Replaced mandatory `ffmpeg.exe` dependency with pure-Rust `CMSH264DecoderMFT` (`Auto` backend with automatic FFmpeg fallback), eliminating the ~45 MB FFmpeg child process.
- **Pure Win32 Native UI**: Replaced `eframe`/`egui`/OpenGL (~140 transitive crates) with a single-process native Win32 GUI (`ComCtl32 v6`, Per-Monitor DPI v2, `Microsoft YaHei UI`, GDI `StretchDIBits` optional preview). Binary shrank from `6.27 MB` to `2.70 MB`; total private RAM while open + streaming 1080p30 dropped from `~155 MB` to `~28 MB` with zero NVIDIA OpenGL DLLs loaded.
- **Wireless ADB & Camera2 Options**: Added one-click USB-to-Wi-Fi ADB (`tcpip 5555`), manual `IP:port` connect/disconnect, zoom ratio, torch, and high-speed Camera2 capture mode.

## [0.1.0] - 2026-12-27

### Added
- Initial native Rust OBS Virtual Camera (`OBSVirtualCamVideo` 33.x SHM) producer and headless `scrcpy-server` v5.2 camera client.
- Bounded drop-oldest NV12 pipeline, single-instance Named Pipe IPC, CLI control, Chinese diagnostics, system tray background operation, and Windows startup integration.
