# CamBridge Testing & Verification Matrix (`TESTING.md`)

Status legend:
- `Not Started` / `Coded` / `Compiled` / `Automated Tests Passed` / `Hardware Verified` / `Manual Verification Pending`

| Area | Automated Unit/Integration | Live Hardware Check | Status |
|---|---|---|---|
| `cambridge-core` config, bounded queue, types | `cargo test -p cambridge-core` | N/A | Not Started |
| `cambridge-vcam` OBS SHM header layout (80B), ring buffer, transforms | `cargo test -p cambridge-vcam` | `vcam_poc` + `ffmpeg -f dshow` | Not Started |
| `cambridge-scrcpy` v5.2 protocol, SPS/PPS merger, camera list parsing | `cargo test -p cambridge-scrcpy` | `capture_poc` on Redmi 23049RAD8C | Not Started |
| End-to-end headless pipeline (Redmi -> OBS VCam) | `cargo test -p cambridge-app` | `cambridge.exe` + `ffmpeg -f dshow` | Not Started |
| GUI, Tray, Minimize-while-streaming, CLI IPC | Unit tests + IPC integration test | Live launch & minimize test | Not Started |
| USB disconnect / reconnect recovery | Unit state-machine tests | Live / simulated disconnect test | Not Started |
| Stability & memory soak check | Automated runtime monitor | Live soak test | Not Started |
| Tencent Meeting / Browser UI visual check | N/A | User manual check | Manual Verification Pending |
