# CamBridge Task Plan & Dependencies (`TASKS.md`)

## Phase 1: Foundation (Coordinator)
- **T0 — Workspace & Shared Core**: Root `Cargo.toml`, `cambridge-core`, docs, verified `cargo test`.

## Phase 2: High-Risk PoCs (Parallel Codex `gpt-6.3-astra` Workers)
- **T1 (PoC A) — `cambridge-vcam`** (`feature/virtual-camera`, Codex `gpt-6.3-astra`, effort `high`):
  - Native Rust OBS 33.0.3 shared memory producer (`OBSVirtualCamVideo`).
  - DirectShow registration check & producer conflict detection.
  - NV12 pixel operations: dynamic color bars + moving marker + frame counter + timestamp overlay; mirror, 90°/180°/270° rotation, aspect-preserving scaling, NV12->RGBA for preview.
  - `vcam_poc` example outputting 1920x1080@30fps NV12.
  - **Acceptance**: Unit tests pass (struct size 80B, offsets, transforms, lifecycle, restart); FFmpeg reads live 1920x1080 changing frames from `OBS Virtual Camera` with OBS Studio closed; exits cleanly and restarts cleanly.
- **T2 (PoC B) — `cambridge-scrcpy`** (`feature/scrcpy-client`, Codex `gpt-6.3-astra`, effort `xhigh`):
  - Dynamic ADB device discovery, server push, scoped `adb reverse` (with `adb forward` fallback) and strict cleanup (never `adb kill-server`).
  - `scrcpy-server` v5.2 discovery, version check, dynamic camera/size enumeration (`list_cameras=true list_camera_sizes=true`).
  - Exact scrcpy v5.2 binary demuxer (dummy byte, 64B device meta, 4B codec_id, 12B session packets, 12B media packets, SPS/PPS merger).
  - `FfmpegPipeDecoder` producing raw NV12 frames with low-latency flags and session-change recovery.
  - `capture_poc` example capturing headless 1920x1080@30fps from selected camera ID with stats.
  - **Acceptance**: Unit tests pass (v5.2 protocol parsing, malformed packets, config merging, camera list parsing); live capture on connected Redmi phone decodes valid 1920x1080 NV12 frames with no scrcpy GUI window and cleans up all ADB forwards/processes on exit.

## Phase 3: Integration & Application (`cambridge-app`)
- **T3 — Core Pipeline, IPC, CLI, Autostart** (`feature/pipeline`, Codex `gpt-6.3-astra`, effort `high`, depends on T1+T2):
  - `PipelineController` connecting `cambridge-scrcpy` -> `BoundedFrameQueue` -> NV12 transforms -> `cambridge-vcam` + optional preview tap.
  - Auto-reconnect on USB disconnect/replug, device monitoring, FPS & drop-frame stats, diagnostics (`--diagnose`).
  - Windows Named Pipe single-instance IPC & full CLI (`--start`, `--stop`, `--tray`, `--list-devices`, `--list-cameras`, `--diagnose`).
  - Optional HKCU Run autostart helper.
- **T4 — Chinese Fluent-Style GUI & System Tray** (`feature/gui`, Codex `gpt-6.2-sol` or `gpt-6.3-astra`, effort `medium`/`high`, depends on T3):
  - `eframe`/`egui` 850x540 Windows 11 Fluent-inspired Chinese UI, CJK font loading, DPI scaling.
  - Device selector, camera selector, resolution/FPS/bitrate, mirror/rotate/scale, optional live preview (zero GPU upload when hidden/minimized/off), Start/Stop button, live FPS/drop stats, diagnostics log view, settings page.
  - `tray-icon` with full Chinese menu (打开主窗口 / 启动摄像头 / 停止摄像头 / 重新连接 / 设置 / 退出); close hides to tray; Exit cleanly releases all resources.

## Phase 4: Independent Review, Packaging & E2E Verification
- **T5 — Independent Code Review** (`review/core`, fresh Codex `gpt-6.3-astra`, effort `high`):
  - Audit concurrency, `unsafe` Rust / SHM safety, resource leaks, disconnect handling, performance, protocol edge cases, license compliance.
- **T6 — Build Scripts, Scoop Manifest, Docs & Release Verification** (Coordinator + optional DSH/Codex helper):
  - `scripts/build-release.ps1`, `scripts/cambridge.json` (Scoop manifest), updated `README.md`, `THIRD_PARTY_NOTICES.md`, `docs/TESTING.md`.
  - Release build, automated test suite, live hardware E2E verification, memory/stability soak test, and clear manual acceptance checklist for Tencent Meeting GUI.
