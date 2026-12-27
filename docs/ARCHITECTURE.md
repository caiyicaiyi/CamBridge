# CamBridge Architecture

## 1. End-to-End Data Pipeline

```text
Android Camera2 (USB)
  └─ scrcpy-server v5.2 (pushed to /data/local/tmp/scrcpy-server.jar, launched via app_process)
       └─ ADB Reverse/Forward USB Socket (localabstract:scrcpy_<8-hex-scid>)
            └─ cambridge-scrcpy::protocol (v5.2 demuxer + H.264 SPS/PPS config merger)
                 └─ cambridge-scrcpy::decoder (FFmpeg low-latency pipe -> raw NV12 frames)
                      └─ BoundedFrameQueue (drop-oldest, capacity <= 2)
                           └─ cambridge-vcam::nv12 (optional mirror / 90° rotate / aspect-preserving scale)
                                ├─ cambridge-vcam::shm (OBSVirtualCamVideo 3-slot NV12 shared memory)
                                │    └─ OBS Virtual Camera DirectShow Filter (obs-virtualcam-module64.dll)
                                │         └─ Tencent Meeting / Chrome / Edge / Brave / FFplay
                                └─ Optional Preview Tap (only converts NV12->RGBA when GUI preview is ON & visible)
```

## 2. Verified Binary Protocol: OBS Studio 33.0.3 Virtual Camera Shared Memory

Verified directly against `obsproject/obs-studio@33.0.3`:
- `plugins/win-dshow/shared-memory-queue.h`
- `plugins/win-dshow/shared-memory-queue.c`
- `plugins/win-dshow/virtualcam-module/virtualcam-filter.cpp`

### Windows Object & Detection
- **COM CLSID**: `HKCR\CLSID\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}` (existence verifies registration).
- **File Mapping Name**: `L"OBSVirtualCamVideo"` (UTF-16 null-terminated).
- **Conflict Detection**: Call `OpenFileMappingW(FILE_MAP_READ, FALSE, L"OBSVirtualCamVideo")` before creating; if it returns a valid handle, close it and return `ProducerConflict` (OBS or another producer is active).

### Shared Memory Layout (`#[repr(C)]`, x86_64 Windows ABI)
```c
enum queue_state {
    SHARED_QUEUE_STATE_INVALID  = 0,
    SHARED_QUEUE_STATE_STARTING = 1,
    SHARED_QUEUE_STATE_READY    = 2,
    SHARED_QUEUE_STATE_STOPPING = 3,
};

struct queue_header {
    volatile uint32_t write_idx;  // offset 0
    volatile uint32_t read_idx;   // offset 4
    volatile uint32_t state;      // offset 8
    uint32_t offsets[3];          // offset 12..24
    uint32_t type;                // offset 24 (0 = SHARED_QUEUE_TYPE_VIDEO)
    uint32_t cx;                  // offset 28 (width)
    uint32_t cy;                  // offset 32 (height)
    // 4 bytes implicit alignment padding (offset 36..40)
    uint64_t interval;            // offset 40 (100ns units: 10_000_000 / fps)
    uint32_t reserved[8];         // offset 48..80
}; // sizeof == 80 bytes
```

### Frame Slot Layout (3 ring-buffer slots, 32-byte aligned)
- `ALIGN_SIZE(s, 32) = (s + 31) & !31`
- `FRAME_HEADER_SIZE = 32`
- `frame_size = cx * cy * 3 / 2` (NV12: Y plane `cx * cy` bytes followed immediately by interleaved UV plane `cx * cy / 2` bytes; width & height must be even).
- `offsets[0] = ALIGN_SIZE(80, 32) = 96`
- `offsets[1] = ALIGN_SIZE(offsets[0] + frame_size + 32, 32)`
- `offsets[2] = ALIGN_SIZE(offsets[1] + frame_size + 32, 32)`
- `total_size = ALIGN_SIZE(offsets[2] + frame_size + 32, 32)`
- Inside each slot `i`:
  - `base + offsets[i]`: `u64` timestamp in nanoseconds (`QueryPerformanceCounter` scaled to ns)
  - `base + offsets[i] + 32`: Y plane (`cx * cy` bytes, tight stride `cx`)
  - `base + offsets[i] + 32 + cx * cy`: UV plane (`cx * cy / 2` bytes, tight stride `cx`)

### Synchronization & Liveness Semantics
- Producer write sequence:
  1. `inc = write_idx.fetch_add(1, AcqRel).wrapping_add(1)` (matches `++qh->write_idx`)
  2. `idx = (inc as usize) % 3`
  3. Write `ts` and NV12 Y + UV planes into slot `idx`
  4. `read_idx.store(inc, Release)`
  5. `state.store(SHARED_QUEUE_STATE_READY, Release)`
- Producer close sequence:
  1. `state.store(SHARED_QUEUE_STATE_STOPPING, Release)`
  2. `UnmapViewOfFile` + `CloseHandle`
- **Important consumer behavior (`virtualcam-filter.cpp`)**: If `read_idx` does not advance for 10 consecutive consumer polls (~333ms at 30fps), the DirectShow filter closes the queue and shows the OBS placeholder. Therefore, when the pipeline is running smoothly it writes continuously, and if upstream briefly stalls we should keep the queue alive or cleanly stop/restart.
- **Note on `obs-virtualcam.txt`**: `VCamFilter` reads `(cx, cy, interval)` directly from `OBSVirtualCamVideo` when `SHARED_QUEUE_STATE_READY` and dynamically rescales via `nv12_scale` if opened before the producer starts. CamBridge does **not** touch `%APPDATA%\obs-virtualcam.txt`.

## 3. Verified Binary Protocol: scrcpy v5.2 (`video_source=camera`)

Verified directly against `Genymobile/scrcpy@v5.2`:
- `doc/develop.md`, `app/src/demuxer.c`, `app/src/server.c`, `server/src/main/java/com/genymobile/scrcpy/Options.java`

### Server Launch & Tunnel
1. Generate random 31-bit `scid` (`0..=0x7fff_ffff`), formatted as 8 lowercase hex chars (`scid=%08x`).
2. Push `scrcpy-server` to `/data/local/tmp/scrcpy-server.jar` via `adb -s <serial> push`.
3. Preferred tunnel (**reverse**, no polling race):
   - Bind local TCP listener on `127.0.0.1:0` (OS-assigned ephemeral port `P`).
   - Run `adb -s <serial> reverse localabstract:scrcpy_<scid> tcp:<P>`.
   - Launch server with `tunnel_forward=false` (default).
   - Fallback (**forward**, if `adb reverse` fails): find ephemeral port, run `adb -s <serial> forward tcp:<P> localabstract:scrcpy_<scid>`, launch with `tunnel_forward=true`, poll connect, and expect 1 dummy byte `0x00` before device metadata!
4. Launch command:
   ```text
   adb -s <serial> shell CLASSPATH=/data/local/tmp/scrcpy-server.jar \
     app_process / com.genymobile.scrcpy.Server <version> \
     scid=<8hex> log_level=info video=true audio=false control=false \
     video_source=camera camera_id=<id> camera_size=<W>x<H> camera_fps=<fps> \
     video_bit_rate=<bps> video_codec=h264 cleanup=true
   ```
   (For camera enumeration: `list_cameras=true list_camera_sizes=true` without opening sockets.)

### Wire Framing (Video Socket — scrcpy v5.2)
1. **Dummy byte** (ONLY when `tunnel_forward=true` and `send_dummy_byte=true`): 1 byte.
2. **Device metadata** (`send_device_meta=true`, default): 64 bytes UTF-8 null-padded device name.
3. **Codec ID** (`send_stream_meta=true`, default): 4 bytes big-endian `u32`:
   - `0x68323634` (`"h264"`), `0x68323635` (`"h265"`), `0x00617631` (`"av1"`)
   - `0` = stream disabled, `1` = device configuration error.
4. **Initial Session Packet** (12 bytes, required for video in scrcpy v5.2!):
   - `header[0] & 0x80 != 0` (MSB bit 7 of byte 0 is `1`)
   - `client_resized = (header[3] & 1) != 0`
   - `width = u32::from_be_bytes(header[4..8])`
   - `height = u32::from_be_bytes(header[8..12])`
5. **Subsequent 12-byte Headers Loop**:
   - If `header[0] & 0x80 != 0`: **Session Packet** (new `width`, `height` on orientation/resolution change).
   - Else (`header[0] & 0x80 == 0`): **Media Packet**:
     - `pts_flags = u64::from_be_bytes(header[0..8])`
     - `is_config = (pts_flags & (1 << 62)) != 0` (SPS/PPS NALUs)
     - `is_keyframe = (pts_flags & (1 << 61)) != 0`
     - `pts_us = pts_flags & ((1 << 61) - 1)`
     - `packet_len = u32::from_be_bytes(header[8..12])` (validate `1..=64 MiB`)
     - Followed by `packet_len` payload bytes.
6. **H.264/H.265 Config Merger** (matches `sc_packet_merger`):
   - Cache the latest config packet (SPS/PPS).
   - Prepend cached config bytes before every subsequent keyframe (or first non-config packet) before feeding to the H.264 decoder.

## 4. Workspace Crates

| Crate | Responsibility |
|---|---|
| `cambridge-core` | Shared config (`AppConfig`), errors (`CamBridgeError`), device/camera models, `Nv12Frame`, `BoundedFrameQueue`, `PipelineStats`, `TransformConfig`, traits |
| `cambridge-vcam` | OBS Virtual Camera `OBSVirtualCamVideo` Windows SHM producer, DirectShow detection, NV12 pixel transforms (mirror, 90/180/270 rotate, aspect scale, NV12<->RGBA), animated test pattern generator, `vcam_poc` example |
| `cambridge-scrcpy` | ADB wrapper (scoped tunnel cleanup), `scrcpy-server` launcher & camera enumerator, scrcpy v5.2 binary demuxer + config merger, FFmpeg low-latency H.264->NV12 decoder, headless capture session, `capture_poc` example |
| `cambridge-app` | `cambridge.exe`: pipeline controller, auto-reconnect, single-instance Windows Named Pipe IPC, CLI (`--start/--stop/--tray/--list-devices/--list-cameras/--diagnose`), system tray, Fluent-inspired Chinese `egui`/`eframe` GUI |
