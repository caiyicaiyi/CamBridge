# Third-Party Notices

CamBridge source code is licensed under the **MIT License** (see [LICENSE](LICENSE)).

When redistributing compiled `cambridge.exe` binaries, include this `THIRD_PARTY_NOTICES.md` file alongside the executable.

---

## 1. External Runtime Components (Process / IPC Boundary Only — Not Linked)

CamBridge invokes or communicates with the following external components installed on the user's system and does **not** statically or dynamically link them into `cambridge.exe`:

1. **Android Debug Bridge (`adb.exe`)** — Android SDK Platform-Tools (`Apache-2.0`)
2. **scrcpy (`scrcpy-server`)** — Genymobile (`Apache-2.0`, https://github.com/Genymobile/scrcpy)
3. **OBS Virtual Camera (`obs-virtualcam-module64.dll` / `32.dll`)** — OBS Project (`GPL-2.0-only`, https://github.com/obsproject/obs-studio) — pre-installed DirectShow filter accessed strictly across the public Windows shared-memory IPC protocol (`OBSVirtualCamVideo`).
4. **FFmpeg (`ffmpeg.exe`, optional fallback only)** — FFmpeg Developers (`LGPL-2.1+` / `GPL-2.0+` depending on the user's installed build, https://ffmpeg.org) — **not required** under the default Windows Media Foundation H.264 decoder; only spawned as an isolated child process if FFmpeg fallback is selected.

---

## 2. Rust Runtime Crate Dependencies (`x86_64-pc-windows-gnullvm`)

Verified via `cargo tree --locked -p cambridge-app --edges normal,no-proc-macro`. All **64 external runtime crates** use exclusively permissive open-source licenses (`MIT`, `Apache-2.0`, `Unlicense`). Zero GPL/AGPL/LGPL crates and zero embedded third-party font files are linked.

- **Apache-2.0 AND MIT**: `dpi 0.1.2`
- **MIT**: `matchers 0.2.0`, `nu-ansi-term 0.50.3`, `sharded-slab 0.1.7`, `strsim 0.11.1`, `tracing 0.1.45`, `tracing-core 0.1.37`, `tracing-log 0.2.0`, `tracing-subscriber 0.3.24`, `winnow 0.5.40`, `zmij 1.0.23`
- **Unlicense OR MIT**: `memchr 2.8.4`
- **MIT OR Apache-2.0**: `anstream 1.0.1`, `anstyle 1.0.15`, `anstyle-parse 1.0.1`, `anstyle-query 1.1.6`, `anstyle-wincon 3.0.12`, `anyhow 1.0.105`, `bitflags 2.13.2`, `cfg-if 1.0.5`, `clap 4.6.10`, `clap_builder 4.6.10`, `clap_lex 1.1.2`, `colorchoice 1.0.6`, `crossbeam-channel 0.5.17`, `crossbeam-utils 0.8.23`, `equivalent 1.0.3`, `hashbrown 0.17.2`, `indexmap 2.15.0`, `is_terminal_polyfill 1.70.2`, `itoa 1.0.19`, `keyboard-types 0.7.0`, `lazy_static 1.5.1`, `log 0.4.35`, `muda 0.16.1`, `once_cell 1.21.4`, `once_cell_polyfill 1.70.2`, `pin-project-lite 0.2.19`, `regex-automata 0.4.19`, `regex-syntax 0.8.12`, `serde 1.0.230`, `serde_core 1.0.230`, `serde_json 1.0.157`, `serde_spanned 0.6.9`, `smallvec 1.16.7`, `thiserror 2.0.24`, `thread_local 1.1.10`, `toml 0.8.2`, `toml_datetime 0.6.3`, `toml_edit 0.20.2`, `tray-icon 0.20.1`, `unicode-segmentation 1.14.0`, `utf8parse 0.2.2`, `windows 0.58.0`, `windows-core 0.58.0`, `windows-link 0.2.1`, `windows-link 0.101.0`, `windows-result 0.2.0`, `windows-strings 0.1.0`, `windows-sys 0.59.0`, `windows-sys 0.61.2`, `windows-sys 0.101.0`, `windows-targets 0.52.6`, `windows_x86_64_gnullvm 0.52.6`.
