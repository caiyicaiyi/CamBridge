# CamBridge Testing & Verification Report (`TESTING.md`)

**Last Verified**: 2026-12-27 (Release `0.2.0`, branch `caiyi/CamBridge`)

## 1. Automated Verification Summary

| Command | Result |
|---|---|
| `cargo fmt --check` | Pass (exit 0) |
| `cargo check --all-targets --locked` | Pass (exit 0) |
| `cargo clippy --all-targets --locked -- -D warnings` | Pass (0 warnings) |
| `cargo test --locked` | **77 passed**, 0 failed, 3 ignored (`cambridge-core`: 10, `cambridge-vcam`: 9, `cambridge-scrcpy`: 21 unit + 6 protocol, `cambridge-app`: 21 lib + 10 bin) |
| `cargo test --locked -p cambridge-scrcpy --lib -- --ignored` | **3 passed**, 0 failed (FFmpeg restart, non-AUD short-timestamp, & Windows Media Foundation 1080p→1088 crop + reconfigure) |
| `.\scripts\build-release.ps1` | Pass — `cambridge.exe` (**2.70 MB**) + `dist/cambridge-0.2.0-win64.zip` |
| v0.2.0 Full Stack Live Benchmark (Visible Win32 GUI + Media Foundation + Redmi 1080p30) | Pass — **28.18 MB** private RAM (**51.75 MB** WS), **0** `ffmpeg.exe`, **0** OpenGL/NVIDIA DLLs, **20.7% of 1 core (0.65% total CPU)**, **30.15 fps / 0 dropped / 0.33 ms**, DirectShow **91 frames / 89 unique hashes**, P2 `--zoom 2.0 --decoder mf` verified (`29.7~30.1 fps`, 0 dropped) |

## 2. Verification Status Matrix

| Verification Item | Status | Evidence |
|---|---|---|
| `cambridge-core` config bounds, TOML serialization, `BoundedFrameQueue` drop-oldest & close wakeup | 已通过自动化测试 | 8 unit tests passing |
| `cambridge-vcam` OBS 33.0.3 SHM layout (80B header, 32B alignment), conflict check, NV12 transforms | 已通过实机验证 | 8 unit tests + `vcam_poc` live FFmpeg DShow (91/91 & 61/61 unique 1080p30 NV12 frames, clean restart, OBS closed) |
| `cambridge-scrcpy` ADB dynamic discovery, scoped tunnels, scrcpy v5.2 demuxer, FFmpeg NV12 decode, unique remote JARs | 已通过实机验证 | 19 unit/protocol + 2 FFmpeg integration tests + Redmi `23049RAD8C` live 1080p30 capture (136 decoded, 0 dropped, 0 leaked tunnels/processes) |
| End-to-end headless & tray-hidden streaming (Redmi → CamBridge → OBS Virtual Camera → DirectShow) | 已通过实机验证 | Release `cambridge.exe --tray --start` + FFmpeg DShow 1920x1080 NV12 @ 30fps, 91 frames / 76~79 unique live hashes while hidden in tray, NO OBS Studio, NO scrcpy window |
| Concurrent `--list-cameras` while streaming (M1) & remote `--start` override rejection (H2) | 已通过实机验证 | Release live check: `--list-cameras` returned all 7 cameras without disturbing stream; `--start --camera-id 1` cleanly rejected (exit 1) |
| Cancellable slow ADB / clean shutdown & zero resource leaks (H1) | 已通过自动化测试 + 实机验证 | Regression test: sleeping fake ADB cancelled in 13 ms; Release `--quit` exited 0 with empty `adb reverse/forward`, empty `/data/local/tmp/cambridge-scrcpy-*.jar`, zero `cambridge`/`ffmpeg`/`scrcpy` processes |
| Release stability, latency & memory monitoring (60s automated soak) | 已通过实机验证（60秒） | 4 samples over ~50s (~1,466 frames): 29.8~30.6 fps, **0 dropped**, publish latency **0.109~0.164 ms**, `cambridge.exe` RAM steady **118.23→119.31 MB**, `ffmpeg.exe` RAM steady **45.86→46.36 MB** |
| License compatibility audit (174 total / 136 external runtime crates + embedded fonts) | 已通过自动化检查 | 0 GPL/AGPL/LGPL Rust crates; full font notices (Hack/Bitstream Vera, OFL-1.1, UFL-1.0, MIT) in `THIRD_PARTY_NOTICES.md` |
| 腾讯会议 / 浏览器真实 GUI 选摄像头画面显示 | 尚未验证（需人工操作） | 见下方人工验收清单 |
| 真实物理拔插 USB 线断开与自动重连恢复 | 尚未验证（需人工操作） | 离线重连状态机已通过自动化测试，真实物理拔插需人工操作 |
| 连续运行 30 分钟长时压测 | 尚未验证（已完成 60 秒实机压测） | 60 秒内存与延迟平稳，30 分钟长测可按需挂机运行 |

## 3. Manual Acceptance Checklist (Minimal Steps)

1. **双击启动与中文界面检查**：双击运行 `target\x86_64-pc-windows-gnullvm\release\cambridge.exe`（或 `dist\cambridge-0.1.0-win64\cambridge.exe`），确认中文界面清晰无乱码、自动连接手机并显示「运行中 · 23049RAD8C · 摄像头 0 (1920x1080)」。
2. **腾讯会议 / 浏览器验收**：在 OBS Studio 未打开的情况下，打开腾讯会议（或浏览器摄像头测试页）选择 **OBS Virtual Camera**，确认画面清晰流畅；点击 CamBridge 窗口右上角关闭（隐藏到系统托盘）或最小化，确认腾讯会议中手机画面持续流畅更新。
3. **物理 USB 拔插验收**：推流中拔掉手机 USB 数据线，确认托盘/界面提示断开并进入重连状态；重新插入 USB 线，确认自动恢复输出。
4. **完全退出验收**：右键系统托盘 CamBridge 图标点击「退出」，确认任务管理器中无 `cambridge.exe`、`ffmpeg.exe`、`scrcpy.exe` 残留。
