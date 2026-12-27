//! A synchronous Annex-B input pipe with independent, continuously drained output pipes.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cambridge_core::{
    BoundedFrameQueue, CamBridgeError::Decoder, Nv12BufferPool, Nv12Frame, PipelineStats,
    Resolution, Result, VideoDecoder,
};

use crate::tools::hidden_command;

const NV12_POOL_CAPACITY: usize = 4;
const MAX_STARTUP_PACKETS: usize = 16;
const MAX_STARTUP_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct StartupPacket {
    data: Vec<u8>,
    is_keyframe: bool,
}

fn ffmpeg_args(hardware_decode: bool) -> Vec<&'static str> {
    let mut args = vec![
        "-hide_banner",
        "-loglevel",
        "error",
        "-fflags",
        "nobuffer",
        "-flags",
        "low_delay",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
    ];
    if hardware_decode {
        args.extend(["-hwaccel", "d3d11va"]);
    } else {
        args.extend(["-threads", "2"]);
    }
    args.extend([
        "-f",
        "h264",
        "-i",
        "pipe:0",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "nv12",
        // Raw Annex-B carries no scrcpy PTS. FFmpeg may infer frame
        // durations of 1/1200000 s and drop nearly every frame when
        // synchronizing to a nominal output rate. Keep every picture.
        "-fps_mode",
        "passthrough",
        "pipe:1",
    ]);
    args
}

// A writer may be blocked in write_all on a full pipe when stop() is called.
// Allow the owner of the capture session to interrupt the child independently.
#[derive(Default)]
pub(crate) struct DecoderControl {
    child: Mutex<Option<Child>>,
    stopped: AtomicBool,
}

impl DecoderControl {
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.stopped.store(true, Ordering::Release);
        self.reap();
    }

    fn reap(&self) {
        let mut slot = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct FfmpegPipeDecoder {
    path: PathBuf,
    hardware_decode: bool,
    active_hardware_decode: bool,
    hw_fallback_done: bool,
    run_start_decoded: u64,
    startup_packets: Vec<StartupPacket>,
    startup_bytes: usize,
    last_stderr: Arc<Mutex<Option<String>>>,
    resolution: Option<Resolution>,
    stdin: Option<ChildStdin>,
    readers: Vec<JoinHandle<()>>,
    first_packet: bool,
    origin: Instant,
    pub(crate) control: Arc<DecoderControl>,
    pub(crate) pool: Arc<Nv12BufferPool>,
    pub(crate) frames: Arc<BoundedFrameQueue<Nv12Frame>>,
    pub(crate) stats: Arc<PipelineStats>,
}

impl FfmpegPipeDecoder {
    pub fn new(path: impl AsRef<Path>, width: u32, height: u32) -> Result<Self> {
        Self::new_with_hardware_decode(path, width, height, false)
    }

    pub fn new_with_hardware_decode(
        path: impl AsRef<Path>,
        width: u32,
        height: u32,
        hardware_decode: bool,
    ) -> Result<Self> {
        let mut decoder = Self {
            path: path.as_ref().to_owned(),
            hardware_decode,
            active_hardware_decode: false,
            hw_fallback_done: false,
            run_start_decoded: 0,
            startup_packets: Vec::new(),
            startup_bytes: 0,
            last_stderr: Arc::default(),
            resolution: None,
            stdin: None,
            readers: vec![],
            first_packet: true,
            origin: Instant::now(),
            control: Arc::default(),
            pool: Nv12BufferPool::new(NV12_POOL_CAPACITY),
            frames: BoundedFrameQueue::new(2),
            stats: Arc::default(),
        };
        decoder.reconfigure(width, height)?;
        Ok(decoder)
    }

    pub fn recycle_frame(&self, frame: Nv12Frame) {
        self.pool.recycle(frame.data);
    }

    pub fn pool(&self) -> Arc<Nv12BufferPool> {
        self.pool.clone()
    }

    fn has_decoded_frame_in_run(&self) -> bool {
        self.stats.frames_decoded.load(Ordering::Relaxed) > self.run_start_decoded
    }

    fn can_fallback_to_software(&self) -> bool {
        self.active_hardware_decode
            && !self.hw_fallback_done
            && !self.control.is_stopped()
            && !self.has_decoded_frame_in_run()
    }

    fn clear_startup_packets(&mut self) {
        if !self.startup_packets.is_empty() {
            self.startup_packets.clear();
            self.startup_packets.shrink_to_fit();
            self.startup_bytes = 0;
        }
    }

    fn record_startup_packet(&mut self, data: &[u8], is_keyframe: bool) {
        if !self.can_fallback_to_software() {
            return;
        }
        if self.startup_packets.len() >= MAX_STARTUP_PACKETS
            || self.startup_bytes.saturating_add(data.len()) > MAX_STARTUP_BYTES
        {
            return;
        }
        self.startup_bytes += data.len();
        self.startup_packets.push(StartupPacket {
            data: data.to_vec(),
            is_keyframe,
        });
    }

    fn launch(&mut self, res: Resolution) -> Result<()> {
        let use_hw = self.hardware_decode && !self.hw_fallback_done;
        if use_hw {
            match self.launch_inner(res, true) {
                Ok(()) => Ok(()),
                Err(e) => {
                    if self.control.is_stopped() {
                        return Err(e);
                    }
                    tracing::warn!(
                        "d3d11va hardware decode launch failed ({e}); falling back to software decode (-threads 2)"
                    );
                    self.hw_fallback_done = true;
                    self.terminate();
                    self.launch_inner(res, false)
                }
            }
        } else {
            self.launch_inner(res, false)
        }
    }

    fn launch_inner(&mut self, res: Resolution, use_hw: bool) -> Result<()> {
        let mut slot = self.control.child.lock().unwrap_or_else(|e| e.into_inner());
        if self.control.stopped.load(Ordering::Acquire) {
            return Err(Decoder("decoder stopped".into()));
        }
        let mut child = hidden_command(&self.path)
            .args(ffmpeg_args(use_hw))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Decoder(format!("starting {}: {e}", self.path.display())))?;
        self.stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        *slot = Some(child);
        drop(slot);

        self.active_hardware_decode = use_hw;
        self.run_start_decoded = self.stats.frames_decoded.load(Ordering::Relaxed);
        *self.last_stderr.lock().unwrap_or_else(|e| e.into_inner()) = None;

        self.stats
            .current_width
            .store(res.width.into(), Ordering::Relaxed);
        self.stats
            .current_height
            .store(res.height.into(), Ordering::Relaxed);
        let pool = self.pool.clone();
        let frames = self.frames.clone();
        let stats = self.stats.clone();
        let origin = self.origin;
        self.readers.push(
            thread::Builder::new()
                .name("nv12".into())
                .spawn(move || read_frames(stdout, res, origin, &pool, &frames, &stats))?,
        );
        let last_stderr = self.last_stderr.clone();
        self.readers.push(
            thread::Builder::new()
                .name("ffmpeg-log".into())
                .spawn(move || {
                    for line in BufReader::new(stderr)
                        .lines()
                        .map_while(std::result::Result::ok)
                    {
                        tracing::warn!(target: "ffmpeg", "{line}");
                        let mut slot = last_stderr.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(line);
                        }
                    }
                })?,
        );
        self.first_packet = true;
        self.resolution = Some(res);
        Ok(())
    }

    fn write_packet(&mut self, data: &[u8], is_keyframe: bool) -> Result<()> {
        let input = self
            .stdin
            .as_mut()
            .ok_or_else(|| Decoder("decoder stopped".into()))?;
        // With nobuffer, stream probing consumes and discards the first access
        // unit. Give the probe its own copy or playback stalls until the next IDR.
        let copies = if self.first_packet && is_keyframe {
            2
        } else {
            1
        };
        for _ in 0..copies {
            input
                .write_all(data)
                .map_err(|e| Decoder(format!("writing to FFmpeg: {e}")))?;
        }
        self.first_packet = false;
        Ok(())
    }

    fn fallback_to_software(&mut self, res: Resolution, reason: &str) -> Result<()> {
        let packets = std::mem::take(&mut self.startup_packets);
        self.startup_bytes = 0;
        self.hw_fallback_done = true;
        self.active_hardware_decode = false;
        self.terminate();
        let detail = self
            .last_stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| reason.to_string());
        tracing::warn!(
            "d3d11va hardware decode failed before first frame ({detail}); falling back to software decode (-threads 2)"
        );
        self.frames.clear();
        self.launch_inner(res, false)?;
        for packet in packets {
            self.write_packet(&packet.data, packet.is_keyframe)?;
        }
        Ok(())
    }

    fn terminate(&mut self) {
        self.stdin.take();
        self.control.reap();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        self.active_hardware_decode = false;
        self.resolution = None;
        self.stats.input_fps_milli.store(0, Ordering::Relaxed);
    }
}

fn read_frames(
    mut reader: impl Read,
    res: Resolution,
    origin: Instant,
    pool: &Nv12BufferPool,
    frames: &BoundedFrameQueue<Nv12Frame>,
    stats: &PipelineStats,
) {
    let byte_len = res.nv12_byte_len();
    let mut start = Instant::now();
    let mut count = 0u64;
    loop {
        let mut data = pool.checkout(byte_len);
        if reader.read_exact(&mut data).is_err() {
            pool.recycle(data);
            break;
        }
        let now = Instant::now();
        let frame = Nv12Frame {
            width: res.width,
            height: res.height,
            timestamp_ns: now.duration_since(origin).as_nanos() as u64,
            sequence: stats.frames_decoded.fetch_add(1, Ordering::Relaxed),
            data,
        };
        if let Some(evicted) = frames.push_drop_oldest_returning(frame) {
            pool.recycle(evicted.data);
            if !frames.is_closed() {
                stats.frames_dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        count += 1;
        let elapsed = now.duration_since(start);
        if elapsed >= Duration::from_secs(1) {
            stats.input_fps_milli.store(
                (count as f64 * 1000.0 / elapsed.as_secs_f64()).round() as u64,
                Ordering::Relaxed,
            );
            start = now;
            count = 0;
        }
    }
}

impl VideoDecoder for FfmpegPipeDecoder {
    fn reconfigure(&mut self, width: u32, height: u32) -> Result<()> {
        let res = Resolution::new(width, height);
        // Reject bogus device metadata before any frame-size arithmetic or allocation.
        if !res.is_valid_nv12() || u64::from(width) * u64::from(height) > 8192 * 8192 {
            return Err(Decoder(format!(
                "invalid or oversized NV12 resolution {width}x{height}"
            )));
        }
        if self.resolution == Some(res) {
            return Ok(());
        }
        self.terminate();
        self.clear_startup_packets();
        self.frames.clear();
        if let Err(e) = self.launch(res) {
            self.terminate();
            return Err(e);
        }
        Ok(())
    }

    fn push_packet(&mut self, data: &[u8], _pts_us: Option<u64>, is_keyframe: bool) -> Result<()> {
        if self.has_decoded_frame_in_run() {
            self.clear_startup_packets();
        } else {
            self.record_startup_packet(data, is_keyframe);
        }
        match self.write_packet(data, is_keyframe) {
            Ok(()) => Ok(()),
            Err(e) => {
                if let Some(res) = self.resolution
                    && self.can_fallback_to_software()
                {
                    return self.fallback_to_software(res, &e.to_string());
                }
                Err(e)
            }
        }
    }

    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<Nv12Frame>> {
        let frame = self.frames.pop_timeout(timeout);
        if frame.is_some() {
            self.clear_startup_packets();
            return Ok(frame);
        }
        if self.readers.first().is_some_and(JoinHandle::is_finished) {
            if let Some(res) = self.resolution
                && self.can_fallback_to_software()
            {
                self.fallback_to_software(res, "FFmpeg output closed before first frame")?;
                return Ok(None);
            }
            return Err(Decoder("FFmpeg output closed".into()));
        }
        Ok(None)
    }

    fn shutdown(&mut self) {
        self.control.cancel();
        self.terminate();
        self.clear_startup_packets();
        self.frames.close();
        self.pool.clear();
    }
}

impl Drop for FfmpegPipeDecoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) enum ActiveDecoder {
    MediaFoundation(crate::mf_decoder::MediaFoundationDecoder),
    Ffmpeg(FfmpegPipeDecoder),
}

impl ActiveDecoder {
    pub(crate) fn backend_name(&self) -> &'static str {
        match self {
            Self::MediaFoundation(_) => "media_foundation",
            Self::Ffmpeg(_) => "ffmpeg",
        }
    }

    pub(crate) fn control(&self) -> &Arc<DecoderControl> {
        match self {
            Self::MediaFoundation(d) => &d.control,
            Self::Ffmpeg(d) => &d.control,
        }
    }

    pub(crate) fn pool(&self) -> Arc<Nv12BufferPool> {
        match self {
            Self::MediaFoundation(d) => d.pool(),
            Self::Ffmpeg(d) => d.pool(),
        }
    }

    pub(crate) fn frames(&self) -> &Arc<BoundedFrameQueue<Nv12Frame>> {
        match self {
            Self::MediaFoundation(d) => &d.frames,
            Self::Ffmpeg(d) => &d.frames,
        }
    }

    pub(crate) fn stats(&self) -> &Arc<PipelineStats> {
        match self {
            Self::MediaFoundation(d) => &d.stats,
            Self::Ffmpeg(d) => &d.stats,
        }
    }
}

impl VideoDecoder for ActiveDecoder {
    fn reconfigure(&mut self, width: u32, height: u32) -> Result<()> {
        match self {
            Self::MediaFoundation(d) => d.reconfigure(width, height),
            Self::Ffmpeg(d) => d.reconfigure(width, height),
        }
    }

    fn push_packet(&mut self, data: &[u8], pts_us: Option<u64>, is_keyframe: bool) -> Result<()> {
        match self {
            Self::MediaFoundation(d) => d.push_packet(data, pts_us, is_keyframe),
            Self::Ffmpeg(d) => d.push_packet(data, pts_us, is_keyframe),
        }
    }

    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<Nv12Frame>> {
        match self {
            Self::MediaFoundation(d) => d.recv_frame(timeout),
            Self::Ffmpeg(d) => d.recv_frame(timeout),
        }
    }

    fn shutdown(&mut self) {
        match self {
            Self::MediaFoundation(d) => d.shutdown(),
            Self::Ffmpeg(d) => d.shutdown(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_frames_do_not_enter_queue() {
        let pool = Nv12BufferPool::new(4);
        let frames = BoundedFrameQueue::new(2);
        let stats = PipelineStats::default();
        let bytes: Vec<_> = (0..23).collect();
        read_frames(
            &bytes[..],
            Resolution::new(2, 2),
            Instant::now(),
            &pool,
            &frames,
            &stats,
        );
        let first = frames.try_pop().unwrap();
        let second = frames.try_pop().unwrap();
        assert_eq!(first.data, &bytes[6..12]);
        assert_eq!(second.data, &bytes[12..18]);
        assert_eq!((first.sequence, second.sequence), (1, 2));
        assert!(first.timestamp_ns <= second.timestamp_ns);
        assert_eq!(stats.snapshot().frames_decoded, 3);
        assert_eq!(stats.snapshot().frames_dropped, 1);
        assert!(frames.is_empty());
    }

    #[test]
    fn pool_reuses_evicted_and_recycled_buffers() {
        let pool = Nv12BufferPool::new(4);
        let frames = BoundedFrameQueue::new(2);
        let stats = PipelineStats::default();
        let pre = pool.checkout(6);
        let pre_ptr = pre.as_ptr();
        pool.recycle(pre);

        // 5 full frames of 6 bytes (2x2 NV12). Only 2 remain in queue (frames 3 and 4).
        let bytes: Vec<u8> = (0..30).collect();
        read_frames(
            &bytes[..],
            Resolution::new(2, 2),
            Instant::now(),
            &pool,
            &frames,
            &stats,
        );

        let f3 = frames.try_pop().unwrap();
        let f4 = frames.try_pop().unwrap();
        assert_eq!((f3.sequence, f4.sequence), (3, 4));
        assert_eq!(stats.snapshot().frames_decoded, 5);
        assert_eq!(stats.snapshot().frames_dropped, 3);

        // The evicted frame buffers were recycled back into the pool, including pre_ptr.
        // Recycle the popped frames as a consumer would, then verify reuse.
        let f3_ptr = f3.data.as_ptr();
        pool.recycle(f3.data);
        pool.recycle(f4.data);

        let mut seen_ptrs = Vec::new();
        for _ in 0..4 {
            seen_ptrs.push(pool.checkout(6).as_ptr());
        }
        assert!(
            seen_ptrs.contains(&pre_ptr),
            "expected pre-allocated buffer pointer to be reused via eviction recycling"
        );
        assert!(
            seen_ptrs.contains(&f3_ptr),
            "expected consumer-recycled buffer pointer to be reused"
        );
    }

    #[test]
    fn ffmpeg_args_select_quiet_software_or_d3d11va_before_format() {
        let sw = ffmpeg_args(false);
        let sw_fmt_pos = sw.windows(2).position(|w| w == ["-f", "h264"]).unwrap();
        let sw_threads_pos = sw
            .windows(2)
            .position(|w| w == ["-threads", "2"])
            .expect("quiet software mode must pass -threads 2");
        assert!(sw_threads_pos < sw_fmt_pos);
        assert!(!sw.contains(&"-hwaccel"));

        let hw = ffmpeg_args(true);
        let hw_fmt_pos = hw.windows(2).position(|w| w == ["-f", "h264"]).unwrap();
        let hw_accel_pos = hw
            .windows(2)
            .position(|w| w == ["-hwaccel", "d3d11va"])
            .expect("hardware decode mode must pass -hwaccel d3d11va");
        assert!(hw_accel_pos < hw_fmt_pos);
        assert!(!hw.contains(&"-threads"));
    }

    #[test]
    fn reject_malformed_dimensions_before_launch() {
        for (w, h) in [(0, 2), (3, 2), (u32::MAX - 1, u32::MAX - 1)] {
            assert!(
                matches!(FfmpegPipeDecoder::new("", w, h), Err(Decoder(s)) if s.contains("resolution"))
            );
        }
    }

    fn synthetic_h264(path: &Path, w: u32, h: u32, options: &[&str]) -> Vec<u8> {
        let stream = hidden_command(path)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=size={w}x{h}:rate=30"),
                "-frames:v",
                "40",
                "-c:v",
                "libx264",
                "-tune",
                "zerolatency",
                "-g",
                "300",
            ])
            .args(options)
            .args(["-f", "h264", "pipe:1"])
            .output()
            .unwrap();
        assert!(
            stream.status.success(),
            "{}",
            String::from_utf8_lossy(&stream.stderr)
        );
        stream.stdout
    }

    #[test]
    #[ignore = "requires local FFmpeg with libx264"]
    fn non_aud_short_timestamps_keep_decoding() {
        let path = crate::tools::find_ffmpeg(&Default::default()).unwrap();
        // Reproduce the phone's 1200k tbr and a single slice per picture.
        // Regular x264 timing hides the output synchronizer's frame drops.
        let stream = synthetic_h264(
            &path,
            128,
            96,
            &[
                "-x264-params",
                "aud=0:threads=1",
                "-bsf:v",
                "h264_metadata=tick_rate=2400000/1",
            ],
        );
        let mut offsets = vec![0];
        for (i, bytes) in stream.windows(4).enumerate() {
            if bytes[..3] == [0, 0, 1] {
                let nal_type = bytes[3] & 0x1f;
                assert_ne!(nal_type, 9, "unexpected access unit delimiter");
                // Keep SPS, PPS, SEI and the first IDR together.
                if nal_type == 1 {
                    // Include the leading zero of a four-byte start code.
                    offsets.push(if i > 0 && stream[i - 1] == 0 {
                        i - 1
                    } else {
                        i
                    });
                }
            }
        }
        offsets.push(stream.len());
        assert_eq!(offsets.len(), 41);
        let mut decoder = FfmpegPipeDecoder::new(&path, 128, 96).unwrap();
        for (i, range) in offsets.windows(2).enumerate() {
            decoder
                .push_packet(&stream[range[0]..range[1]], None, i == 0)
                .unwrap();
        }
        // Keep stdin open, as in live capture. Allow for parser and encoder delay.
        let deadline = Instant::now() + Duration::from_secs(3);
        while decoder.stats.snapshot().frames_decoded < 35 && Instant::now() < deadline {
            decoder.recv_frame(Duration::from_millis(50)).unwrap();
        }
        let decoded = decoder.stats.snapshot().frames_decoded;
        assert!(
            decoded >= 35,
            "only {decoded} of 40 pictures reached stdout"
        );
    }

    #[test]
    #[ignore = "requires local FFmpeg with libx264"]
    fn synthetic_h264_restart() {
        let path = crate::tools::find_ffmpeg(&Default::default()).unwrap();
        let mut decoder = FfmpegPipeDecoder::new(&path, 128, 96).unwrap();
        let mut previous = None;
        for (w, h) in [(128, 96), (96, 128)] {
            let stream = synthetic_h264(&path, w, h, &["-x264-params", "aud=1"]);
            decoder.reconfigure(w, h).unwrap();
            assert!(decoder.frames.is_empty());
            let offsets: Vec<_> = stream
                .windows(5)
                .enumerate()
                .filter_map(|(i, b)| (b == [0, 0, 0, 1, 9]).then_some(i))
                .chain([stream.len()])
                .collect();
            assert_eq!(offsets.len(), 41);
            for (i, range) in offsets.windows(2).enumerate() {
                decoder
                    .push_packet(&stream[range[0]..range[1]], None, i == 0)
                    .unwrap();
            }
            let frame = decoder.recv_frame(Duration::from_secs(3)).unwrap().unwrap();
            assert_eq!((frame.width, frame.height), (w, h));
            assert_eq!(frame.data.len(), Resolution::new(w, h).nv12_byte_len());
            assert!(frame.y_plane().iter().any(|&y| y > 100));
            assert!(previous.is_none_or(|n| frame.sequence > n));
            previous = Some(frame.sequence);
        }
        decoder.shutdown();
        assert!(decoder.frames.is_closed());
        assert!(decoder.control.child.lock().unwrap().is_none());
    }
}
