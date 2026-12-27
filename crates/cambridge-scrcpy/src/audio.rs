//! Pure-Rust Windows WASAPI audio render endpoint enumeration and PCM playback.
//!
//! Plays 48 kHz, 2-channel stereo, 16-bit signed little-endian PCM frames
//! streamed by `scrcpy-server` v5.2 (`audio_source=mic`, `audio_codec=raw`).

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cambridge_core::{AudioOutputDevice, CamBridgeError, Result};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, IAudioClient, IAudioRenderClient,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole,
    eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_BITS_PER_SAMPLE: u16 = 16;
pub const AUDIO_BLOCK_ALIGN: usize =
    (AUDIO_CHANNELS as usize) * (AUDIO_BITS_PER_SAMPLE as usize / 8);
pub const AUDIO_AVG_BYTES_PER_SEC: u32 = AUDIO_SAMPLE_RATE * AUDIO_BLOCK_ALIGN as u32;
/// Target WASAPI shared-mode buffer duration: 60 ms in 100-nanosecond units.
pub const AUDIO_BUFFER_DURATION_100NS: i64 = 600_000;
/// Maximum queued incoming PCM bytes (~80 ms) before oldest frames are dropped.
pub const AUDIO_MAX_QUEUED_BYTES: usize =
    (AUDIO_SAMPLE_RATE as usize) * AUDIO_BLOCK_ALIGN * 80 / 1000;

fn io_err(context: &str, err: impl std::fmt::Display) -> CamBridgeError {
    CamBridgeError::Io(io::Error::other(format!("{context}: {err}")))
}

/// RAII wrapper for COM initialization on the current thread.
///
/// Treats `S_OK` and `S_FALSE` as owned initialization (calls `CoUninitialize` on drop)
/// and `RPC_E_CHANGED_MODE` as already initialized in a different apartment (does NOT
/// call `CoUninitialize`).
struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_mta() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(io_err("CoInitializeEx failed", hr))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn take_pwstr(pwstr: PWSTR) -> Result<String> {
    if pwstr.is_null() {
        return Ok(String::new());
    }
    let result =
        unsafe { pwstr.to_string() }.map_err(|e| io_err("invalid UTF-16 audio device string", e));
    unsafe {
        CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
    }
    result
}

fn device_id(device: &IMMDevice) -> Result<String> {
    let raw = unsafe { device.GetId() }.map_err(|e| io_err("IMMDevice::GetId failed", e))?;
    take_pwstr(raw)
}

fn device_friendly_name(device: &IMMDevice) -> String {
    let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return "Unknown Audio Output".to_owned();
    };
    let Ok(prop) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
        return "Unknown Audio Output".to_owned();
    };
    let name = prop.to_string();
    if name.is_empty() {
        "Unknown Audio Output".to_owned()
    } else {
        name
    }
}

/// Enumerate active Windows audio render (output) endpoints via WASAPI.
pub fn list_audio_output_devices() -> Result<Vec<AudioOutputDevice>> {
    let _com = ComGuard::init_mta()?;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| io_err("CoCreateInstance(MMDeviceEnumerator) failed", e))?;

    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .ok()
        .and_then(|dev| device_id(&dev).ok());

    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| io_err("EnumAudioEndpoints(eRender) failed", e))?;

    let count = unsafe { collection.GetCount() }
        .map_err(|e| io_err("IMMDeviceCollection::GetCount failed", e))?;

    let mut devices = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let Ok(dev) = (unsafe { collection.Item(idx) }) else {
            continue;
        };
        let Ok(id) = device_id(&dev) else {
            continue;
        };
        let name = device_friendly_name(&dev);
        let is_default = default_id.as_deref() == Some(id.as_str());
        devices.push(AudioOutputDevice {
            id,
            name,
            is_default,
        });
    }

    devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(devices)
}

/// Lock-free live gain and mute state shared between the UI/controller and audio thread.
#[derive(Debug)]
pub struct AudioControls {
    gain_bits: AtomicU32,
    muted: AtomicBool,
}

impl Default for AudioControls {
    fn default() -> Self {
        Self::new(1.0, false)
    }
}

impl AudioControls {
    pub fn new(gain: f32, muted: bool) -> Self {
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            1.0
        };
        Self {
            gain_bits: AtomicU32::new(clamped.to_bits()),
            muted: AtomicBool::new(muted),
        }
    }

    pub fn set_gain(&self, gain: f32) {
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            return;
        };
        self.gain_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }
}

/// Apply live gain (`0.0..=2.0`) and mute to interleaved 16-bit signed little-endian PCM.
///
/// Samples are saturated to `i16::MIN..=i16::MAX` to avoid wraparound clipping.
/// An odd trailing byte (if present) is safely ignored when scaling.
pub fn apply_gain_s16le(pcm: &mut [u8], gain: f32, muted: bool) {
    if muted || !gain.is_finite() || gain <= 0.0 {
        pcm.fill(0);
        return;
    }
    let gain = gain.clamp(0.0, 2.0);
    if (gain - 1.0).abs() <= f32::EPSILON {
        return;
    }
    for chunk in pcm.as_chunks_mut::<2>().0 {
        let sample = i16::from_le_bytes(*chunk);
        let scaled = (f32::from(sample) * gain)
            .round()
            .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        *chunk = scaled.to_le_bytes();
    }
}

/// Bounded drop-oldest byte queue aligned to `AUDIO_BLOCK_ALIGN` (4 bytes/frame).
struct BoundedPcmQueue {
    bytes: VecDeque<u8>,
    max_bytes: usize,
}

impl BoundedPcmQueue {
    fn new(max_bytes: usize) -> Self {
        let aligned = max_bytes - (max_bytes % AUDIO_BLOCK_ALIGN);
        Self {
            bytes: VecDeque::with_capacity(aligned),
            max_bytes: aligned.max(AUDIO_BLOCK_ALIGN),
        }
    }

    fn push_and_trim(&mut self, data: &[u8]) -> usize {
        if data.is_empty() {
            return 0;
        }
        if data.len() >= self.max_bytes {
            let dropped = self.bytes.len() + (data.len() - self.max_bytes);
            let start = data.len() - self.max_bytes;
            self.bytes.clear();
            self.bytes.extend(&data[start..]);
            return dropped;
        }
        self.bytes.extend(data);
        let overflow = self.bytes.len().saturating_sub(self.max_bytes);
        if overflow > 0 {
            let drop_bytes = overflow
                .next_multiple_of(AUDIO_BLOCK_ALIGN)
                .min(self.bytes.len());
            self.bytes.drain(..drop_bytes);
            return drop_bytes;
        }
        0
    }

    fn available_frames(&self) -> usize {
        self.bytes.len() / AUDIO_BLOCK_ALIGN
    }

    fn drain_into(&mut self, dst: &mut [u8]) {
        let mut written = 0;
        let (front, back) = self.bytes.as_slices();
        let first = front.len().min(dst.len());
        dst[..first].copy_from_slice(&front[..first]);
        written += first;
        if written < dst.len() {
            let second = back.len().min(dst.len() - written);
            dst[written..written + second].copy_from_slice(&back[..second]);
            written += second;
        }
        self.bytes.drain(..written);
    }
}

/// Shared-mode Windows WASAPI output stream for 48 kHz stereo S16LE PCM.
pub struct WasapiOutput {
    render_client: Option<IAudioRenderClient>,
    audio_client: Option<IAudioClient>,
    buffer_frames: u32,
    controls: Arc<AudioControls>,
    queue: BoundedPcmQueue,
    carry: [u8; AUDIO_BLOCK_ALIGN],
    carry_len: usize,
    scratch: Vec<u8>,
    // MUST remain the last field so COM interfaces are released before CoUninitialize().
    _com: ComGuard,
}

impl WasapiOutput {
    /// Open the specified render endpoint by ID, or the default console output if `None`.
    pub fn open(device_id: Option<&str>, controls: Arc<AudioControls>) -> Result<Self> {
        let com = ComGuard::init_mta()?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| io_err("CoCreateInstance(MMDeviceEnumerator) failed", e))?;

        let device: IMMDevice = match device_id.filter(|s| !s.trim().is_empty()) {
            Some(id) => {
                let id_w = HSTRING::from(id);
                unsafe { enumerator.GetDevice(PCWSTR(id_w.as_ptr())) }
                    .map_err(|e| io_err("IMMDeviceEnumerator::GetDevice failed", e))?
            }
            None => unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                .map_err(|e| io_err("GetDefaultAudioEndpoint(eRender, eConsole) failed", e))?,
        };

        let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| io_err("IMMDevice::Activate(IAudioClient) failed", e))?;

        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: AUDIO_CHANNELS,
            nSamplesPerSec: AUDIO_SAMPLE_RATE,
            nAvgBytesPerSec: AUDIO_AVG_BYTES_PER_SEC,
            nBlockAlign: AUDIO_BLOCK_ALIGN as u16,
            wBitsPerSample: AUDIO_BITS_PER_SAMPLE,
            cbSize: 0,
        };

        unsafe {
            audio_client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                AUDIO_BUFFER_DURATION_100NS,
                0,
                &format,
                None,
            )
        }
        .map_err(|e| io_err("IAudioClient::Initialize failed", e))?;

        let buffer_frames = unsafe { audio_client.GetBufferSize() }
            .map_err(|e| io_err("IAudioClient::GetBufferSize failed", e))?;

        let render_client: IAudioRenderClient = unsafe { audio_client.GetService() }
            .map_err(|e| io_err("IAudioClient::GetService(IAudioRenderClient) failed", e))?;

        unsafe { audio_client.Start() }.map_err(|e| io_err("IAudioClient::Start failed", e))?;

        Ok(Self {
            render_client: Some(render_client),
            audio_client: Some(audio_client),
            buffer_frames,
            controls,
            queue: BoundedPcmQueue::new(AUDIO_MAX_QUEUED_BYTES),
            carry: [0; AUDIO_BLOCK_ALIGN],
            carry_len: 0,
            scratch: Vec::new(),
            _com: com,
        })
    }

    pub fn controls(&self) -> Arc<AudioControls> {
        self.controls.clone()
    }

    pub fn set_gain(&self, gain: f32) {
        self.controls.set_gain(gain);
    }

    pub fn set_muted(&self, muted: bool) {
        self.controls.set_muted(muted);
    }

    /// Write raw 48 kHz stereo S16LE PCM bytes without blocking capture.
    ///
    /// Applies live gain/mute and drops oldest buffered PCM bytes if the render
    /// queue exceeds ~80 ms under backpressure.
    pub fn write_pcm(&mut self, pcm: &[u8]) -> Result<()> {
        if pcm.is_empty() {
            return Ok(());
        }
        self.flush()?;

        self.scratch.clear();
        if self.carry_len > 0 {
            self.scratch
                .extend_from_slice(&self.carry[..self.carry_len]);
            self.carry_len = 0;
        }
        self.scratch.extend_from_slice(pcm);
        let remainder = self.scratch.len() % AUDIO_BLOCK_ALIGN;
        let aligned_len = self.scratch.len() - remainder;
        if remainder > 0 {
            self.carry[..remainder].copy_from_slice(&self.scratch[aligned_len..]);
            self.carry_len = remainder;
            self.scratch.truncate(aligned_len);
        }
        if self.scratch.is_empty() {
            return Ok(());
        }

        let gain = self.controls.gain();
        let muted = self.controls.is_muted();
        apply_gain_s16le(&mut self.scratch, gain, muted);

        let dropped = self.queue.push_and_trim(&self.scratch);
        if dropped > 0 {
            tracing::debug!(
                dropped_bytes = dropped,
                "dropped oldest PCM bytes under backpressure"
            );
        }

        self.flush()
    }

    fn flush(&mut self) -> Result<()> {
        let queued_frames = self.queue.available_frames();
        if queued_frames == 0 {
            return Ok(());
        }
        let (Some(audio_client), Some(render_client)) = (&self.audio_client, &self.render_client)
        else {
            return Ok(());
        };
        let padding = unsafe { audio_client.GetCurrentPadding() }
            .map_err(|e| io_err("IAudioClient::GetCurrentPadding failed", e))?;
        let available_frames = self.buffer_frames.saturating_sub(padding) as usize;
        let frames_to_write = available_frames.min(queued_frames);
        if frames_to_write == 0 {
            return Ok(());
        }
        let byte_len = frames_to_write * AUDIO_BLOCK_ALIGN;
        let ptr = unsafe { render_client.GetBuffer(frames_to_write as u32) }
            .map_err(|e| io_err("IAudioRenderClient::GetBuffer failed", e))?;
        unsafe {
            let dst = std::slice::from_raw_parts_mut(ptr, byte_len);
            self.queue.drain_into(dst);
            render_client.ReleaseBuffer(frames_to_write as u32, 0)
        }
        .map_err(|e| io_err("IAudioRenderClient::ReleaseBuffer failed", e))?;
        Ok(())
    }
}

impl Drop for WasapiOutput {
    fn drop(&mut self) {
        if let Some(client) = &self.audio_client {
            unsafe {
                let _ = client.Stop();
            }
        }
        // Release COM interfaces explicitly before _com runs CoUninitialize().
        self.render_client = None;
        self.audio_client = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_gain_unity_is_noop() {
        let original = [0x01u8, 0x02, 0xFF, 0x7F, 0x00, 0x80];
        let mut buf = original;
        apply_gain_s16le(&mut buf, 1.0, false);
        assert_eq!(buf, original);
    }

    #[test]
    fn apply_gain_mute_zeros_entire_buffer() {
        let mut buf = [0x12u8, 0x34, 0x56, 0x78, 0x9A];
        apply_gain_s16le(&mut buf, 1.5, true);
        assert_eq!(buf, [0; 5]);
    }

    #[test]
    fn apply_gain_double_clamps_without_wraparound() {
        let samples = [20_000i16, -20_000i16, 1000i16, -1000i16, 0i16];
        let mut buf = Vec::new();
        for s in samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        apply_gain_s16le(&mut buf, 2.0, false);
        let decoded: Vec<i16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect();
        assert_eq!(decoded, vec![i16::MAX, i16::MIN, 2000, -2000, 0]);
    }

    #[test]
    fn apply_gain_odd_trailing_byte_is_safe() {
        let mut buf = [0x00u8, 0x10, 0xAB];
        apply_gain_s16le(&mut buf, 0.5, false);
        assert_eq!(i16::from_le_bytes([buf[0], buf[1]]), 0x0800);
        assert_eq!(buf[2], 0xAB);
    }

    #[test]
    fn audio_controls_clamps_and_updates() {
        let controls = AudioControls::new(3.5, false);
        assert!((controls.gain() - 2.0).abs() < f32::EPSILON);
        controls.set_gain(-1.0);
        assert!((controls.gain() - 0.0).abs() < f32::EPSILON);
        controls.set_gain(f32::NAN);
        assert!((controls.gain() - 0.0).abs() < f32::EPSILON);
        controls.set_gain(1.25);
        assert!((controls.gain() - 1.25).abs() < f32::EPSILON);
        assert!(!controls.is_muted());
        controls.set_muted(true);
        assert!(controls.is_muted());
    }

    #[test]
    fn bounded_pcm_queue_drops_oldest_aligned_bytes() {
        let mut queue = BoundedPcmQueue::new(12); // 3 frames
        assert_eq!(queue.push_and_trim(&[1, 1, 1, 1, 2, 2, 2, 2]), 0);
        let dropped = queue.push_and_trim(&[3, 3, 3, 3, 4, 4, 4, 4]);
        assert_eq!(dropped, 4);
        assert_eq!(queue.available_frames(), 3);
        let mut out = [0u8; 12];
        queue.drain_into(&mut out);
        assert_eq!(out, [2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4]);
    }

    #[test]
    fn list_audio_output_devices_succeeds() {
        let devices = list_audio_output_devices().expect("WASAPI enumeration should succeed");
        for dev in &devices {
            assert!(!dev.id.is_empty());
        }
    }
}
