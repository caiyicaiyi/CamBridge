# CamBridge Testing & Verification Matrix (`TESTING.md`)

Status legend:
- `Not Started` / `Coded` / `Compiled` / `Automated Tests Passed` / `Hardware Verified` / `Manual Verification Pending`

| Area | Automated Unit/Integration | Live Hardware Check | Status |
|---|---|---|---|
| `cambridge-core` config, bounded queue, types | `cargo test -p cambridge-core` (5 passed) | N/A | Automated Tests Passed |
| `cambridge-vcam` OBS SHM header layout (80B), ring buffer, transforms | `cargo test -p cambridge-vcam` (8 passed) | `vcam_poc` + `ffmpeg -f dshow` (91/91 & 61/61 unique NV12 1080p@30fps frames, restart OK) | Hardware Verified |
| `cambridge-scrcpy` v5.2 protocol, SPS/PPS merger, camera list parsing | `cargo test -p cambridge-scrcpy` (15 passed + 2 FFmpeg integration passed) | `capture_poc` on Redmi 23049RAD8C (1920x1080@30fps, 136 decoded, 0 dropped, 0 leaked tunnels/ffmpeg) | Hardware Verified |
| End-to-end headless pipeline (Redmi -> OBS VCam) | `cargo test -p cambridge-app` (13 passed) | `cambridge.exe --headless-run 9` + `ffmpeg -f dshow` (91 frames, 89 unique live frames, 1080p@30fps, 0 dropped, 0 leaked processes/tunnels) | Hardware Verified |
| GUI, Tray, Minimize-while-streaming, CLI IPC | `cargo test -p cambridge-app` (18 passed: 13 lib + 5 GUI/tray) | `cambridge.exe --tray --start` + FFmpeg DShow (91/76 live frames while hidden) + `--status`/`--stop`/`--start`/`--quit` (exit 0, 0 leaks) | Hardware Verified |
| USB disconnect / reconnect recovery | Unit state-machine tests | Live / simulated disconnect test | Not Started |
| Stability & memory soak check | Automated runtime monitor | Live soak test | Not Started |
| Tencent Meeting / Browser UI visual check | N/A | User manual check | Manual Verification Pending |
