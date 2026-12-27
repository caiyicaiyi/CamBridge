# Third-Party Notices

CamBridge itself is licensed under the **MIT License**.

## External Runtime Dependencies (Not Statically Linked)

CamBridge invokes or communicates with the following external components across OS process or IPC/DirectShow boundaries:

1. **Android Debug Bridge (`adb`)** — Android SDK Platform-Tools (Apache-2.0 License)
   - Invoked as an external CLI process for USB device discovery and port forwarding.
2. **scrcpy (`scrcpy-server`)** — Genymobile (Apache-2.0 License, https://github.com/Genymobile/scrcpy)
   - Pushed to `/data/local/tmp/scrcpy-server.jar` and executed on the Android device over ADB.
3. **FFmpeg (`ffmpeg.exe`)** — FFmpeg Developers (LGPL-2.1+ / GPL-2.0+ depending on user-installed build, https://ffmpeg.org)
   - Invoked as an external child process over stdin/stdout pipes for H.264 -> NV12 decoding; not linked into CamBridge.
4. **OBS Virtual Camera (`obs-virtualcam-module64.dll` / `32.dll`)** — OBS Project (GPL-2.0-only, https://github.com/obsproject/obs-studio)
   - Pre-installed Windows DirectShow virtual camera filter; CamBridge implements a clean-room Rust producer writing to the public `OBSVirtualCamVideo` shared-memory IPC interface.

## Rust Crate Dependencies

All Rust crate dependencies in `Cargo.lock` use permissive open-source licenses (MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, BSL-1.0). The final dependency license audit will be updated prior to release.
