//! Pure-Rust, in-process Windows Media Foundation H.264 -> NV12 decoder.
//!
//! Uses Windows' built-in `CLSID_CMSH264DecoderMFT` (`msmpeg2vdec.dll`) with zero
//! external FFmpeg process.

use std::mem::{ManuallyDrop, size_of};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use cambridge_core::{
    BoundedFrameQueue, CamBridgeError::Decoder, Nv12BufferPool, Nv12Frame, PipelineStats,
    Resolution, Result, VideoDecoder,
};
use windows::Win32::Foundation::{E_FAIL, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform, MF_E_NO_MORE_TYPES,
    MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_VERSION, MFCreateAlignedMemoryBuffer,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFGetStrideForBitmapInfoHeader,
    MFMediaType_Video, MFSTARTUP_LITE, MFShutdown, MFStartup, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoArea,
    MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{GUID, Interface};

use crate::decoder::DecoderControl;

const NV12_POOL_CAPACITY: usize = 4;
const NV12_FOURCC: u32 = u32::from_le_bytes(*b"NV12");
const MAX_STREAM_CHANGES_PER_DRAIN: usize = 8;

/// `CLSID_CMSH264DecoderMFT` (`{62CE7E72-4C71-4D20-B15D-452831A87D9D}`).
const CLSID_CMSH264_DECODER_MFT: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);

/// `CODECAPI_AVLowLatencyMode` (`{9C27891A-ED7A-40E1-88E8-B22727A024EE}`).
const CODECAPI_AV_LOW_LATENCY_MODE: GUID = GUID::from_u128(0x9c27891a_ed7a_40e1_88e8_b22727a024ee);

/// Layout describing how a visible NV12 frame sits inside a possibly padded/aligned
/// Media Foundation output surface (for example `1920x1088` macroblock-aligned storage
/// with a `1920x1080` visible aperture and `2048`-byte row stride).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Nv12Layout {
    pub enc_width: u32,
    pub enc_height: u32,
    pub off_x: u32,
    pub off_y: u32,
    pub vis_width: u32,
    pub vis_height: u32,
}

impl Nv12Layout {
    pub(crate) fn visible_resolution(self) -> Resolution {
        Resolution::new(self.vis_width, self.vis_height)
    }

    pub(crate) fn from_media_type(
        enc_width: u32,
        enc_height: u32,
        aperture: Option<(i32, i32, i32, i32)>,
        requested: Resolution,
    ) -> Self {
        let enc_w = enc_width.max(2) & !1;
        let enc_h = enc_height.max(2) & !1;
        let (raw_ox, raw_oy, raw_vw, raw_vh) = match aperture {
            Some((ox, oy, vw, vh)) if vw >= 2 && vh >= 2 => {
                let ox = ox.max(0) as u32;
                let oy = oy.max(0) as u32;
                (ox, oy, vw as u32, vh as u32)
            }
            _ => (0, 0, requested.width, requested.height),
        };
        let off_x = (raw_ox & !1).min(enc_w.saturating_sub(2));
        let off_y = (raw_oy & !1).min(enc_h.saturating_sub(2));
        let max_w = enc_w - off_x;
        let max_h = enc_h - off_y;
        let vis_width = (raw_vw.min(max_w) & !1).max(2);
        let vis_height = (raw_vh.min(max_h) & !1).max(2);
        Self {
            enc_width: enc_w,
            enc_height: enc_h,
            off_x,
            off_y,
            vis_width,
            vis_height,
        }
    }
}

/// Extract a tightly-packed NV12 frame (`[Y: vis_w*vis_h | UV: vis_w*vis_h/2]`)
/// from a strided, possibly macroblock-aligned NV12 surface slice with positive stride.
///
/// The UV plane ALWAYS begins at `enc_height * stride`, NOT `vis_height * stride`
/// (critical for 1080p H.264 where `enc_height` is typically `1088`).
pub(crate) fn extract_nv12_from_strided_surface(
    src: &[u8],
    stride: usize,
    layout: Nv12Layout,
    dst: &mut [u8],
) -> Result<()> {
    let vis_w = layout.vis_width as usize;
    let vis_h = layout.vis_height as usize;
    let enc_h = layout.enc_height as usize;
    let off_x = layout.off_x as usize;
    let off_y = layout.off_y as usize;

    let min_width_in_row = off_x
        .checked_add(vis_w)
        .ok_or_else(|| Decoder("NV12 row width overflow".into()))?;
    if stride < min_width_in_row {
        return Err(Decoder(format!(
            "NV12 stride {stride} smaller than crop end {min_width_in_row}"
        )));
    }
    let uv_base = enc_h
        .checked_mul(stride)
        .ok_or_else(|| Decoder("NV12 UV plane offset overflow".into()))?;
    let uv_rows = vis_h / 2;
    let y_end_row = off_y
        .checked_add(vis_h)
        .ok_or_else(|| Decoder("NV12 Y row range overflow".into()))?;
    let uv_end_row = (off_y / 2)
        .checked_add(uv_rows)
        .ok_or_else(|| Decoder("NV12 UV row range overflow".into()))?;
    let needed_y_end = y_end_row
        .saturating_sub(1)
        .checked_mul(stride)
        .and_then(|o| o.checked_add(min_width_in_row))
        .ok_or_else(|| Decoder("NV12 Y source length overflow".into()))?;
    let needed_uv_end = uv_base
        .checked_add(uv_end_row.saturating_sub(1).saturating_mul(stride))
        .and_then(|o| o.checked_add(min_width_in_row))
        .ok_or_else(|| Decoder("NV12 UV source length overflow".into()))?;
    let required_src = needed_y_end.max(needed_uv_end);
    if src.len() < required_src {
        return Err(Decoder(format!(
            "NV12 source buffer too small: got {}, need at least {}",
            src.len(),
            required_src
        )));
    }
    let dst_y_len = vis_w * vis_h;
    let dst_uv_len = vis_w * uv_rows;
    if dst.len() != dst_y_len + dst_uv_len {
        return Err(Decoder(format!(
            "NV12 destination buffer mismatch: got {}, expected {}",
            dst.len(),
            dst_y_len + dst_uv_len
        )));
    }

    let (dst_y, dst_uv) = dst.split_at_mut(dst_y_len);
    for row in 0..vis_h {
        let src_start = (off_y + row) * stride + off_x;
        let dst_start = row * vis_w;
        dst_y[dst_start..dst_start + vis_w].copy_from_slice(&src[src_start..src_start + vis_w]);
    }
    let uv_off_y = off_y / 2;
    for row in 0..uv_rows {
        let src_start = uv_base + (uv_off_y + row) * stride + off_x;
        let dst_start = row * vis_w;
        dst_uv[dst_start..dst_start + vis_w].copy_from_slice(&src[src_start..src_start + vis_w]);
    }
    Ok(())
}

/// Extract NV12 rows from a raw `IMF2DBuffer::Lock2D` pointer supporting both positive
/// and negative pitch.
///
/// # Safety
/// Caller must ensure `scanline0` points to a valid locked NV12 2D surface covering
/// `layout.enc_height` luma rows and `layout.enc_height / 2` chroma rows at step `pitch`.
unsafe fn extract_nv12_from_2d_ptr(
    scanline0: *const u8,
    pitch: i32,
    layout: Nv12Layout,
    dst: &mut [u8],
) -> Result<()> {
    if pitch == 0 {
        return Err(Decoder("IMF2DBuffer returned zero pitch".into()));
    }
    let vis_w = layout.vis_width as usize;
    let vis_h = layout.vis_height as usize;
    let enc_h = layout.enc_height as isize;
    let off_x = layout.off_x as usize;
    let off_y = layout.off_y as isize;
    let uv_rows = vis_h / 2;
    let pitch_isize = pitch as isize;

    let min_width_in_row = off_x + vis_w;
    if (pitch.unsigned_abs() as usize) < min_width_in_row {
        return Err(Decoder(format!(
            "IMF2DBuffer pitch {pitch} smaller than crop end {min_width_in_row}"
        )));
    }
    let dst_y_len = vis_w * vis_h;
    let dst_uv_len = vis_w * uv_rows;
    if dst.len() != dst_y_len + dst_uv_len {
        return Err(Decoder(format!(
            "NV12 destination buffer mismatch: got {}, expected {}",
            dst.len(),
            dst_y_len + dst_uv_len
        )));
    }

    let (dst_y, dst_uv) = dst.split_at_mut(dst_y_len);
    for row in 0..vis_h {
        let src_row = unsafe {
            scanline0
                .offset((off_y + row as isize) * pitch_isize)
                .add(off_x)
        };
        let dst_start = row * vis_w;
        unsafe {
            ptr::copy_nonoverlapping(src_row, dst_y[dst_start..].as_mut_ptr(), vis_w);
        }
    }
    let uv_off_y = off_y / 2;
    for row in 0..uv_rows {
        let src_row = unsafe {
            scanline0
                .offset((enc_h + uv_off_y + row as isize) * pitch_isize)
                .add(off_x)
        };
        let dst_start = row * vis_w;
        unsafe {
            ptr::copy_nonoverlapping(src_row, dst_uv[dst_start..].as_mut_ptr(), vis_w);
        }
    }
    Ok(())
}

/// RAII guard for COM (MTA) + Media Foundation platform lifetime on the owning thread.
struct MfSession {
    mf_started: bool,
    com_owned: bool,
}

impl MfSession {
    fn start() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_owned = if hr == S_OK || hr == S_FALSE {
            true
        } else if hr == RPC_E_CHANGED_MODE {
            tracing::debug!("COM already initialized in another apartment mode; continuing");
            false
        } else {
            return Err(Decoder(format!("CoInitializeEx failed: {hr:?}")));
        };
        let mut session = Self {
            mf_started: false,
            com_owned,
        };
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
            .map_err(|e| Decoder(format!("MFStartup failed: {e}")))?;
        session.mf_started = true;
        Ok(session)
    }
}

impl Drop for MfSession {
    fn drop(&mut self) {
        if self.mf_started {
            let _ = unsafe { MFShutdown() };
        }
        if self.com_owned {
            unsafe { CoUninitialize() };
        }
    }
}

struct Lock2DGuard<'a>(&'a IMF2DBuffer);

impl Drop for Lock2DGuard<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Unlock2D() };
    }
}

struct MediaBufferLockGuard<'a>(&'a IMFMediaBuffer);

impl Drop for MediaBufferLockGuard<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Unlock() };
    }
}

/// Owns all COM/Media Foundation objects for a single decoder instance.
///
/// Field order is significant: `output_sample` and `mft` are dropped BEFORE `_session`
/// so all MF/COM interfaces are released prior to `MFShutdown()` and `CoUninitialize()`.
struct MfCore {
    output_sample: Option<IMFSample>,
    mft_provides_samples: bool,
    layout: Nv12Layout,
    default_stride: i32,
    mft: IMFTransform,
    _session: MfSession,
}

impl MfCore {
    fn create(requested: Resolution) -> Result<Self> {
        let session = MfSession::start()?;
        let mft: IMFTransform =
            unsafe { CoCreateInstance(&CLSID_CMSH264_DECODER_MFT, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| Decoder(format!("CoCreateInstance(CMSH264DecoderMFT) failed: {e}")))?;

        // Enable low-latency decoding when supported by the MFT.
        if let Ok(attrs) = unsafe { mft.GetAttributes() }
            && let Err(e) = unsafe { attrs.SetUINT32(&CODECAPI_AV_LOW_LATENCY_MODE, 1) }
        {
            tracing::debug!("CODECAPI_AVLowLatencyMode not set: {e}");
        }

        let in_type = create_h264_input_type(requested)?;
        unsafe { mft.SetInputType(0, &in_type, 0) }
            .map_err(|e| Decoder(format!("MFT SetInputType(H264) failed: {e}")))?;

        let mut core = Self {
            output_sample: None,
            mft_provides_samples: false,
            layout: Nv12Layout::from_media_type(requested.width, requested.height, None, requested),
            default_stride: requested.width as i32,
            mft,
            _session: session,
        };
        core.configure_output_nv12(requested)?;

        unsafe {
            core.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
        }
        .map_err(|e| Decoder(format!("MFT BEGIN_STREAMING failed: {e}")))?;
        unsafe {
            core.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
        }
        .map_err(|e| Decoder(format!("MFT START_OF_STREAM failed: {e}")))?;
        Ok(core)
    }

    fn configure_output_nv12(&mut self, requested: Resolution) -> Result<()> {
        let mut selected: Option<IMFMediaType> = None;
        for index in 0..64u32 {
            match unsafe { self.mft.GetOutputAvailableType(0, index) } {
                Ok(media_type) => {
                    if let Ok(subtype) = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) }
                        && subtype == MFVideoFormat_NV12
                    {
                        unsafe { self.mft.SetOutputType(0, &media_type, 0) }
                            .map_err(|e| Decoder(format!("MFT SetOutputType(NV12) failed: {e}")))?;
                        selected = Some(media_type);
                        break;
                    }
                }
                Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
                Err(e) => {
                    return Err(Decoder(format!(
                        "MFT GetOutputAvailableType({index}) failed: {e}"
                    )));
                }
            }
        }
        let fallback_type = selected
            .ok_or_else(|| Decoder("CMSH264DecoderMFT did not advertise NV12 output".into()))?;
        let current_type = unsafe { self.mft.GetOutputCurrentType(0) }.unwrap_or(fallback_type);

        let (enc_width, enc_height) = unsafe { current_type.GetUINT64(&MF_MT_FRAME_SIZE) }
            .map(|packed| ((packed >> 32) as u32, packed as u32))
            .unwrap_or((requested.width, requested.height));
        let aperture = read_display_aperture(&current_type);
        let layout = Nv12Layout::from_media_type(enc_width, enc_height, aperture, requested);

        let default_stride = match unsafe { current_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
            Ok(raw) if raw != 0 => raw as i32,
            _ => unsafe { MFGetStrideForBitmapInfoHeader(NV12_FOURCC, layout.enc_width) }
                .unwrap_or(layout.enc_width as i32),
        };
        let default_stride = if default_stride == 0 {
            layout.enc_width as i32
        } else {
            default_stride
        };

        let stream_info = unsafe { self.mft.GetOutputStreamInfo(0) }
            .map_err(|e| Decoder(format!("MFT GetOutputStreamInfo failed: {e}")))?;
        let flags = stream_info.dwFlags;
        let provides = (flags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0
            || ((flags & MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0
                && stream_info.cbSize == 0);

        self.output_sample = if provides {
            None
        } else {
            let min_bytes = (default_stride.unsigned_abs() as usize)
                .saturating_mul(layout.enc_height as usize)
                .saturating_mul(3)
                / 2;
            let buf_size = (stream_info.cbSize as usize).max(min_bytes);
            if buf_size > u32::MAX as usize {
                return Err(Decoder(format!(
                    "MF output buffer size overflow: {buf_size}"
                )));
            }
            let buffer = if stream_info.cbAlignment > 0 {
                unsafe { MFCreateAlignedMemoryBuffer(buf_size as u32, stream_info.cbAlignment) }
            } else {
                unsafe { MFCreateMemoryBuffer(buf_size as u32) }
            }
            .map_err(|e| Decoder(format!("MF output buffer allocation failed: {e}")))?;
            let sample = unsafe { MFCreateSample() }
                .map_err(|e| Decoder(format!("MFCreateSample(output) failed: {e}")))?;
            unsafe { sample.AddBuffer(&buffer) }
                .map_err(|e| Decoder(format!("IMFSample::AddBuffer(output) failed: {e}")))?;
            Some(sample)
        };
        self.mft_provides_samples = provides;
        self.layout = layout;
        self.default_stride = default_stride;
        tracing::debug!(
            enc_w = layout.enc_width,
            enc_h = layout.enc_height,
            off_x = layout.off_x,
            off_y = layout.off_y,
            vis_w = layout.vis_width,
            vis_h = layout.vis_height,
            stride = default_stride,
            cb_size = stream_info.cbSize,
            cb_align = stream_info.cbAlignment,
            dw_flags = flags,
            mft_provides = provides,
            "configured Media Foundation NV12 output"
        );
        Ok(())
    }

    fn flush(&self) {
        let _ = unsafe { self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0) };
        let _ = unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
    }
}

impl Drop for MfCore {
    fn drop(&mut self) {
        self.flush();
    }
}

fn create_h264_input_type(res: Resolution) -> Result<IMFMediaType> {
    let media_type =
        unsafe { MFCreateMediaType() }.map_err(|e| Decoder(format!("MFCreateMediaType: {e}")))?;
    unsafe { media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video) }
        .map_err(|e| Decoder(format!("SetGUID(MF_MT_MAJOR_TYPE): {e}")))?;
    unsafe { media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264) }
        .map_err(|e| Decoder(format!("SetGUID(MF_MT_SUBTYPE): {e}")))?;
    let packed_size = (u64::from(res.width) << 32) | u64::from(res.height);
    unsafe { media_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size) }
        .map_err(|e| Decoder(format!("SetUINT64(MF_MT_FRAME_SIZE): {e}")))?;
    unsafe { media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32) }
        .map_err(|e| Decoder(format!("SetUINT32(MF_MT_INTERLACE_MODE): {e}")))?;
    Ok(media_type)
}

fn read_display_aperture(media_type: &IMFMediaType) -> Option<(i32, i32, i32, i32)> {
    let mut blob = [0u8; size_of::<MFVideoArea>()];
    let mut size = 0u32;
    unsafe { media_type.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut blob, Some(&mut size)) }
        .ok()?;
    if (size as usize) < size_of::<MFVideoArea>() {
        return None;
    }
    let area: MFVideoArea = unsafe { ptr::read_unaligned(blob.as_ptr().cast::<MFVideoArea>()) };
    if area.Area.cx <= 0 || area.Area.cy <= 0 {
        return None;
    }
    Some((
        i32::from(area.OffsetX.value),
        i32::from(area.OffsetY.value),
        area.Area.cx,
        area.Area.cy,
    ))
}

fn build_input_sample(data: &[u8], pts_us: Option<u64>) -> Result<IMFSample> {
    if data.len() > u32::MAX as usize {
        return Err(Decoder(format!("H.264 packet too large: {}", data.len())));
    }
    let buffer = unsafe { MFCreateMemoryBuffer(data.len() as u32) }
        .map_err(|e| Decoder(format!("MFCreateMemoryBuffer(input) failed: {e}")))?;
    {
        let mut ptr_dst = ptr::null_mut();
        unsafe { buffer.Lock(&mut ptr_dst, None, None) }
            .map_err(|e| Decoder(format!("IMFMediaBuffer::Lock(input) failed: {e}")))?;
        let _guard = MediaBufferLockGuard(&buffer);
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), ptr_dst, data.len());
        }
    }
    unsafe { buffer.SetCurrentLength(data.len() as u32) }
        .map_err(|e| Decoder(format!("SetCurrentLength(input) failed: {e}")))?;
    let sample =
        unsafe { MFCreateSample() }.map_err(|e| Decoder(format!("MFCreateSample failed: {e}")))?;
    unsafe { sample.AddBuffer(&buffer) }
        .map_err(|e| Decoder(format!("IMFSample::AddBuffer(input) failed: {e}")))?;
    if let Some(pts) = pts_us {
        let hns = (pts.saturating_mul(10)).min(i64::MAX as u64) as i64;
        let _ = unsafe { sample.SetSampleTime(hns) };
    }
    Ok(sample)
}

fn validate_resolution(width: u32, height: u32) -> Result<Resolution> {
    let res = Resolution::new(width, height);
    if !res.is_valid_nv12() || u64::from(width) * u64::from(height) > 8192 * 8192 {
        return Err(Decoder(format!(
            "invalid or oversized NV12 resolution {width}x{height}"
        )));
    }
    Ok(res)
}

/// Pure-Rust Windows Media Foundation H.264 -> NV12 decoder implementing `VideoDecoder`.
pub struct MediaFoundationDecoder {
    requested: Resolution,
    core: Option<MfCore>,
    origin: Instant,
    fps_window_start: Instant,
    fps_window_count: u64,
    pub(crate) control: Arc<DecoderControl>,
    pub(crate) pool: Arc<Nv12BufferPool>,
    pub(crate) frames: Arc<BoundedFrameQueue<Nv12Frame>>,
    pub(crate) stats: Arc<PipelineStats>,
}

// SAFETY: `core` is always created lazily on the single thread that calls
// `push_packet`/`reconfigure` inside an MTA (`COINIT_MULTITHREADED`) session, and
// `new()` probes and immediately drops its temporary MFT on the calling thread so no
// cross-apartment COM interface pointers ever move between threads.
unsafe impl Send for MediaFoundationDecoder {}

impl MediaFoundationDecoder {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let requested = validate_resolution(width, height)?;
        // Probe MFT availability immediately so `DecoderBackend::Auto` can fall back
        // to FFmpeg cleanly before starting capture if Media Foundation is unavailable.
        // Drop the probe on the calling thread so no COM pointer crosses threads.
        let probe = MfCore::create(requested)?;
        let initial_vis = probe.layout.visible_resolution();
        drop(probe);

        let now = Instant::now();
        let stats = Arc::new(PipelineStats::default());
        stats
            .current_width
            .store(initial_vis.width.into(), Ordering::Relaxed);
        stats
            .current_height
            .store(initial_vis.height.into(), Ordering::Relaxed);
        Ok(Self {
            requested,
            core: None,
            origin: now,
            fps_window_start: now,
            fps_window_count: 0,
            control: Arc::default(),
            pool: Nv12BufferPool::new(NV12_POOL_CAPACITY),
            frames: BoundedFrameQueue::new(2),
            stats,
        })
    }

    pub fn recycle_frame(&self, frame: Nv12Frame) {
        self.pool.recycle(frame.data);
    }

    pub fn pool(&self) -> Arc<Nv12BufferPool> {
        self.pool.clone()
    }

    fn clear_queued_frames(&self) {
        while let Some(frame) = self.frames.try_pop() {
            self.pool.recycle(frame.data);
        }
    }

    fn ensure_core(&mut self) -> Result<&mut MfCore> {
        if self.core.is_none() {
            let core = MfCore::create(self.requested)?;
            let vis = core.layout.visible_resolution();
            self.stats
                .current_width
                .store(vis.width.into(), Ordering::Relaxed);
            self.stats
                .current_height
                .store(vis.height.into(), Ordering::Relaxed);
            self.core = Some(core);
        }
        Ok(self.core.as_mut().expect("just initialized"))
    }

    fn drain_outputs(&mut self) -> Result<()> {
        let mut stream_changes = 0usize;
        loop {
            let (layout, default_stride, sample_opt) = {
                let core = match self.core.as_mut() {
                    Some(c) => c,
                    None => return Ok(()),
                };
                let input_sample = if core.mft_provides_samples {
                    None
                } else {
                    let sample = core
                        .output_sample
                        .clone()
                        .ok_or_else(|| Decoder("MF output sample missing".into()))?;
                    if let Ok(buf) = unsafe { sample.GetBufferByIndex(0) } {
                        let _ = unsafe { buf.SetCurrentLength(0) };
                    }
                    Some(sample)
                };
                let mut output_buffers = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(input_sample),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let res = unsafe { core.mft.ProcessOutput(0, &mut output_buffers, &mut status) };

                // Always reclaim COM references placed in ManuallyDrop so nothing leaks.
                let [out_buf] = output_buffers;
                let out_sample = ManuallyDrop::into_inner(out_buf.pSample);
                let _out_events = ManuallyDrop::into_inner(out_buf.pEvents);

                match res {
                    Ok(()) => {
                        let sample = out_sample.ok_or_else(|| {
                            Decoder("MFT ProcessOutput succeeded without returning a sample".into())
                        })?;
                        (core.layout, core.default_stride, Some(sample))
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        drop(out_sample);
                        stream_changes += 1;
                        if stream_changes > MAX_STREAM_CHANGES_PER_DRAIN {
                            return Err(Decoder(
                                "MFT exceeded maximum consecutive stream-change negotiations"
                                    .into(),
                            ));
                        }
                        core.configure_output_nv12(self.requested)?;
                        let vis = core.layout.visible_resolution();
                        self.stats
                            .current_width
                            .store(vis.width.into(), Ordering::Relaxed);
                        self.stats
                            .current_height
                            .store(vis.height.into(), Ordering::Relaxed);
                        continue;
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                        return Ok(());
                    }
                    Err(e) => {
                        return Err(Decoder(format!("MFT ProcessOutput failed: {e}")));
                    }
                }
            };

            if let Some(sample) = sample_opt {
                let frame = self.copy_sample_to_frame(&sample, layout, default_stride)?;
                if let Some(evicted) = self.frames.push_drop_oldest_returning(frame) {
                    self.pool.recycle(evicted.data);
                    if !self.frames.is_closed() {
                        self.stats.frames_dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
                self.fps_window_count += 1;
                let now = Instant::now();
                let elapsed = now.duration_since(self.fps_window_start);
                if elapsed >= Duration::from_secs(1) {
                    self.stats.input_fps_milli.store(
                        (self.fps_window_count as f64 * 1000.0 / elapsed.as_secs_f64()).round()
                            as u64,
                        Ordering::Relaxed,
                    );
                    self.fps_window_start = now;
                    self.fps_window_count = 0;
                }
            }
        }
    }

    fn copy_sample_to_frame(
        &self,
        sample: &IMFSample,
        layout: Nv12Layout,
        default_stride: i32,
    ) -> Result<Nv12Frame> {
        let buffer = match unsafe { sample.GetBufferCount() } {
            Ok(1) => unsafe { sample.GetBufferByIndex(0) }
                .map_err(|e| Decoder(format!("IMFSample::GetBufferByIndex failed: {e}")))?,
            _ => unsafe { sample.ConvertToContiguousBuffer() }.map_err(|e| {
                Decoder(format!("IMFSample::ConvertToContiguousBuffer failed: {e}"))
            })?,
        };

        let vis = layout.visible_resolution();
        let mut data = self.pool.checkout(vis.nv12_byte_len());

        let copy_result = if let Ok(buf_2d) = buffer.cast::<IMF2DBuffer>() {
            let mut scanline0 = ptr::null_mut();
            let mut pitch = 0i32;
            unsafe { buf_2d.Lock2D(&mut scanline0, &mut pitch) }
                .map_err(|e| Decoder(format!("IMF2DBuffer::Lock2D failed: {e}")))?;
            let _guard = Lock2DGuard(&buf_2d);
            unsafe { extract_nv12_from_2d_ptr(scanline0, pitch, layout, &mut data) }
        } else {
            let mut raw_ptr = ptr::null_mut();
            let mut current_len = 0u32;
            unsafe { buffer.Lock(&mut raw_ptr, None, Some(&mut current_len)) }
                .map_err(|e| Decoder(format!("IMFMediaBuffer::Lock failed: {e}")))?;
            let _guard = MediaBufferLockGuard(&buffer);
            if default_stride <= 0 {
                Err(Decoder(format!(
                    "unsupported negative/zero linear stride {default_stride} without IMF2DBuffer"
                )))
            } else {
                let slice = unsafe {
                    std::slice::from_raw_parts(raw_ptr.cast_const(), current_len as usize)
                };
                extract_nv12_from_strided_surface(slice, default_stride as usize, layout, &mut data)
            }
        };

        if let Err(e) = copy_result {
            self.pool.recycle(data);
            return Err(e);
        }

        let now = Instant::now();
        self.stats
            .current_width
            .store(vis.width.into(), Ordering::Relaxed);
        self.stats
            .current_height
            .store(vis.height.into(), Ordering::Relaxed);
        Ok(Nv12Frame {
            width: vis.width,
            height: vis.height,
            timestamp_ns: now.duration_since(self.origin).as_nanos() as u64,
            sequence: self.stats.frames_decoded.fetch_add(1, Ordering::Relaxed),
            data,
        })
    }
}

impl VideoDecoder for MediaFoundationDecoder {
    fn reconfigure(&mut self, width: u32, height: u32) -> Result<()> {
        let res = validate_resolution(width, height)?;
        if res == self.requested && self.core.is_some() {
            return Ok(());
        }
        self.requested = res;
        self.clear_queued_frames();
        self.stats.input_fps_milli.store(0, Ordering::Relaxed);
        self.fps_window_start = Instant::now();
        self.fps_window_count = 0;

        // Flush and destroy existing MFT before creating a fresh instance for the new size.
        self.core = None;
        let core = MfCore::create(res)?;
        let vis = core.layout.visible_resolution();
        self.stats
            .current_width
            .store(vis.width.into(), Ordering::Relaxed);
        self.stats
            .current_height
            .store(vis.height.into(), Ordering::Relaxed);
        self.core = Some(core);
        Ok(())
    }

    fn push_packet(&mut self, data: &[u8], pts_us: Option<u64>, _is_keyframe: bool) -> Result<()> {
        if self.control.is_stopped() {
            return Err(Decoder("decoder stopped".into()));
        }
        if data.is_empty() {
            return Ok(());
        }
        let sample = build_input_sample(data, pts_us)?;
        let input_res = {
            let core = self.ensure_core()?;
            unsafe { core.mft.ProcessInput(0, &sample, 0) }
        };
        match input_res {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_NOTACCEPTING => {
                // Output queue inside the MFT is full; drain first and retry once.
                self.drain_outputs()?;
                let core = self.ensure_core()?;
                unsafe { core.mft.ProcessInput(0, &sample, 0) }.map_err(|e2| {
                    if e2.code() == E_FAIL {
                        Decoder(format!("MFT ProcessInput failed after drain: {e2}"))
                    } else {
                        Decoder(format!("MFT ProcessInput retry failed: {e2}"))
                    }
                })?;
            }
            Err(e) => return Err(Decoder(format!("MFT ProcessInput failed: {e}"))),
        }
        self.drain_outputs()
    }

    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<Nv12Frame>> {
        Ok(self.frames.pop_timeout(timeout))
    }

    fn shutdown(&mut self) {
        self.control.cancel();
        // Drop COM/MF objects first so MFShutdown/CoUninitialize happen cleanly on this thread.
        self.core = None;
        self.clear_queued_frames();
        self.frames.close();
        self.pool.clear();
        self.stats.input_fps_milli.store(0, Ordering::Relaxed);
    }
}

impl Drop for MediaFoundationDecoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::hidden_command;

    #[test]
    fn extract_nv12_crops_1088_to_1080_with_2048_stride() {
        let layout = Nv12Layout {
            enc_width: 1920,
            enc_height: 1088,
            off_x: 0,
            off_y: 0,
            vis_width: 1920,
            vis_height: 1080,
        };
        let stride = 2048usize;
        let enc_h = 1088usize;
        let total_src = stride * (enc_h + enc_h / 2);
        // Fill entire surface (including padding columns and rows 1080..1088) with 0xAA sentinel.
        let mut src = vec![0xAAu8; total_src];

        // Fill visible Y rows 0..1080, cols 0..1920 with deterministic pattern.
        for row in 0..1080usize {
            let base = row * stride;
            for col in 0..1920usize {
                src[base + col] = ((row * 7 + col * 3) & 0xFF) as u8;
            }
        }
        // Fill Y padding rows 1080..1088 with 0x55 so accidental UV offset at row 1080 is caught immediately.
        for row in 1080..1088usize {
            src[row * stride..row * stride + 1920].fill(0x55);
        }
        // Fill visible UV rows 0..540 starting at row 1088!
        let uv_base = enc_h * stride;
        for row in 0..540usize {
            let base = uv_base + row * stride;
            for col in 0..1920usize {
                src[base + col] = (128u8).wrapping_add(((row + col) & 0x3F) as u8);
            }
        }

        let vis = layout.visible_resolution();
        let mut dst = vec![0u8; vis.nv12_byte_len()];
        extract_nv12_from_strided_surface(&src, stride, layout, &mut dst).unwrap();

        let y_len = vis.y_plane_len();
        let (dst_y, dst_uv) = dst.split_at(y_len);
        for row in 0..1080usize {
            let y_row = &dst_y[row * 1920..(row + 1) * 1920];
            assert!(
                y_row
                    .iter()
                    .enumerate()
                    .all(|(col, &v)| v == ((row * 7 + col * 3) & 0xFF) as u8)
            );
        }
        for row in 0..540usize {
            let uv_row = &dst_uv[row * 1920..(row + 1) * 1920];
            assert!(
                uv_row
                    .iter()
                    .enumerate()
                    .all(|(col, &v)| v == (128u8).wrapping_add(((row + col) & 0x3F) as u8))
            );
        }
    }

    #[test]
    fn extract_nv12_applies_nonzero_even_aperture_offset() {
        let layout = Nv12Layout::from_media_type(16, 16, Some((4, 2, 8, 8)), Resolution::new(8, 8));
        assert_eq!(layout.off_x, 4);
        assert_eq!(layout.off_y, 2);
        assert_eq!(layout.vis_width, 8);
        assert_eq!(layout.vis_height, 8);

        let stride = 32usize;
        let mut src = vec![0xFFu8; stride * 24];
        for row in 0..8usize {
            let s = (2 + row) * stride + 4;
            for col in 0..8usize {
                src[s + col] = (row * 10 + col) as u8;
            }
        }
        for row in 0..4usize {
            let s = (16 + 1 + row) * stride + 4;
            for col in 0..8usize {
                src[s + col] = (100 + row * 10 + col) as u8;
            }
        }
        let mut dst = vec![0u8; Resolution::new(8, 8).nv12_byte_len()];
        extract_nv12_from_strided_surface(&src, stride, layout, &mut dst).unwrap();
        assert_eq!(&dst[0..8], &[0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(&dst[56..64], &[70, 71, 72, 73, 74, 75, 76, 77]);
        assert_eq!(&dst[64..72], &[100, 101, 102, 103, 104, 105, 106, 107]);
        assert_eq!(&dst[88..96], &[130, 131, 132, 133, 134, 135, 136, 137]);
    }

    #[test]
    fn reject_malformed_dimensions() {
        for (w, h) in [(0, 2), (3, 2), (16, 17), (u32::MAX - 1, u32::MAX - 1)] {
            assert!(
                matches!(MediaFoundationDecoder::new(w, h), Err(Decoder(s)) if s.contains("resolution"))
            );
        }
    }

    fn encode_synthetic_h264(ffmpeg_path: &std::path::Path, w: u32, h: u32) -> Vec<u8> {
        let output = hidden_command(ffmpeg_path)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=size={w}x{h}:rate=30"),
                "-frames:v",
                "30",
                "-c:v",
                "libx264",
                "-tune",
                "zerolatency",
                "-g",
                "30",
                "-x264-params",
                "aud=1",
                "-f",
                "h264",
                "pipe:1",
            ])
            .output()
            .expect("ffmpeg test stream generation");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn split_annex_b_aus(stream: &[u8]) -> Vec<&[u8]> {
        let mut offsets: Vec<usize> = stream
            .windows(5)
            .enumerate()
            .filter_map(|(i, b)| (b == [0, 0, 0, 1, 9]).then_some(i))
            .collect();
        if offsets.is_empty() {
            return vec![stream];
        }
        offsets.push(stream.len());
        offsets.windows(2).map(|r| &stream[r[0]..r[1]]).collect()
    }

    #[test]
    #[ignore = "requires local FFmpeg only to synthesize H.264 test vectors"]
    fn mf_decodes_synthetic_h264_1080p_and_reconfigures() {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "debug".into()),
            )
            .with_test_writer()
            .try_init();
        let ffmpeg = crate::tools::find_ffmpeg(&Default::default()).unwrap();
        let mut decoder = MediaFoundationDecoder::new(1920, 1080).unwrap();
        let mut prev_seq = None;

        for (w, h) in [(1920u32, 1080u32), (1280u32, 720u32)] {
            let stream = encode_synthetic_h264(&ffmpeg, w, h);
            let aus = split_annex_b_aus(&stream);
            assert!(aus.len() >= 20, "expected >=20 AUs, got {}", aus.len());

            decoder.reconfigure(w, h).unwrap();
            assert!(decoder.frames.is_empty());

            let mut received = Vec::new();
            for (idx, au) in aus.iter().enumerate() {
                decoder
                    .push_packet(au, Some(idx as u64 * 33_333), idx == 0)
                    .unwrap();
                while let Some(frame) = decoder.recv_frame(Duration::ZERO).unwrap() {
                    let expected = Resolution::new(w, h);
                    assert_eq!((frame.width, frame.height), (w, h));
                    assert_eq!(frame.data.len(), expected.nv12_byte_len());
                    if let Some(p) = prev_seq {
                        assert!(frame.sequence > p);
                    }
                    prev_seq = Some(frame.sequence);
                    received.push(frame);
                }
            }
            assert!(
                !received.is_empty(),
                "expected at least 1 decoded frame for {w}x{h}"
            );
            let last = received.pop().unwrap();
            let y_avg = last.y_plane().iter().map(|&v| u64::from(v)).sum::<u64>() as f64
                / last.y_plane().len() as f64;
            let uv_spread =
                last.uv_plane().iter().max().unwrap() - last.uv_plane().iter().min().unwrap();
            assert!(
                y_avg > 16.0,
                "decoded {w}x{h} frame looks black: avg_Y={y_avg}"
            );
            assert!(
                uv_spread > 20,
                "decoded {w}x{h} UV plane looks flat/broken: spread={uv_spread}"
            );
            for frame in received {
                decoder.recycle_frame(frame);
            }
            decoder.recycle_frame(last);
        }

        decoder.shutdown();
        assert!(decoder.frames.is_closed());
        assert!(decoder.core.is_none());
    }
}
