//! A synchronous Annex-B input pipe with independent, continuously drained output pipes.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cambridge_core::{
    BoundedFrameQueue, CamBridgeError::Decoder, Nv12Frame, PipelineStats, Resolution, Result,
    VideoDecoder,
};

use crate::tools::hidden_command;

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
    resolution: Option<Resolution>,
    stdin: Option<ChildStdin>,
    readers: Vec<JoinHandle<()>>,
    first_packet: bool,
    origin: Instant,
    pub(crate) control: Arc<DecoderControl>,
    pub(crate) frames: Arc<BoundedFrameQueue<Nv12Frame>>,
    pub(crate) stats: Arc<PipelineStats>,
}

impl FfmpegPipeDecoder {
    pub fn new(path: impl AsRef<Path>, width: u32, height: u32) -> Result<Self> {
        let mut decoder = Self {
            path: path.as_ref().to_owned(),
            resolution: None,
            stdin: None,
            readers: vec![],
            first_packet: true,
            origin: Instant::now(),
            control: Arc::default(),
            frames: BoundedFrameQueue::new(2),
            stats: Arc::default(),
        };
        decoder.reconfigure(width, height)?;
        Ok(decoder)
    }

    fn launch(&mut self, res: Resolution) -> Result<()> {
        let mut slot = self.control.child.lock().unwrap_or_else(|e| e.into_inner());
        if self.control.stopped.load(Ordering::Acquire) {
            return Err(Decoder("decoder stopped".into()));
        }
        let mut child = hidden_command(&self.path)
            .args([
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
            ])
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

        self.stats
            .current_width
            .store(res.width.into(), Ordering::Relaxed);
        self.stats
            .current_height
            .store(res.height.into(), Ordering::Relaxed);
        let frames = self.frames.clone();
        let stats = self.stats.clone();
        let origin = self.origin;
        self.readers.push(
            thread::Builder::new()
                .name("nv12".into())
                .spawn(move || read_frames(stdout, res, origin, &frames, &stats))?,
        );
        self.readers.push(
            thread::Builder::new()
                .name("ffmpeg-log".into())
                .spawn(move || {
                    for line in BufReader::new(stderr)
                        .lines()
                        .map_while(std::result::Result::ok)
                    {
                        tracing::warn!(target: "ffmpeg", "{line}");
                    }
                })?,
        );
        self.first_packet = true;
        self.resolution = Some(res);
        Ok(())
    }

    fn terminate(&mut self) {
        self.stdin.take();
        self.control.reap();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        self.resolution = None;
        self.stats.input_fps_milli.store(0, Ordering::Relaxed);
    }
}

fn read_frames(
    mut reader: impl Read,
    res: Resolution,
    origin: Instant,
    frames: &BoundedFrameQueue<Nv12Frame>,
    stats: &PipelineStats,
) {
    let mut start = Instant::now();
    let mut count = 0u64;
    loop {
        let mut data = vec![0; res.nv12_byte_len()];
        if reader.read_exact(&mut data).is_err() {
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
        if frames.push_drop_oldest(frame) {
            stats.frames_dropped.fetch_add(1, Ordering::Relaxed);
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
        self.frames.clear();
        if let Err(e) = self.launch(res) {
            self.terminate();
            return Err(e);
        }
        Ok(())
    }

    fn push_packet(&mut self, data: &[u8], _pts_us: Option<u64>, is_keyframe: bool) -> Result<()> {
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

    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<Nv12Frame>> {
        let frame = self.frames.pop_timeout(timeout);
        if frame.is_none() && self.readers.first().is_some_and(JoinHandle::is_finished) {
            return Err(Decoder("FFmpeg output closed".into()));
        }
        Ok(frame)
    }

    fn shutdown(&mut self) {
        self.control.cancel();
        self.terminate();
        self.frames.close();
    }
}

impl Drop for FfmpegPipeDecoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_frames_do_not_enter_queue() {
        let frames = BoundedFrameQueue::new(2);
        let stats = PipelineStats::default();
        let bytes: Vec<_> = (0..23).collect();
        read_frames(
            &bytes[..],
            Resolution::new(2, 2),
            Instant::now(),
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
