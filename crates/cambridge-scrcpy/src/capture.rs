use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cambridge_core::{
    AppConfig, BoundedFrameQueue, CamBridgeError, CaptureSession, DecoderBackend, Nv12BufferPool,
    Nv12Frame, PipelineStats, Result, VideoDecoder,
};

use crate::adb::{AdbClient, AdbTunnel, TunnelMode, check_cancel};
use crate::audio::{AudioControls, WasapiOutput};
use crate::decoder::{ActiveDecoder, DecoderControl, FfmpegPipeDecoder};
use crate::mf_decoder::MediaFoundationDecoder;
use crate::protocol::{
    AudioHandshake, CODEC_ID_H264, DemuxEvent, H264ConfigMerger, ScrcpyAudioDemuxer,
    ScrcpyVideoDemuxer, encode_set_torch, encode_zoom_in, encode_zoom_out,
};
use crate::{ScrcpyServerProcess, ToolPaths, tools::discover_tools_cancellable};

const TIMEOUT: Duration = Duration::from_secs(10);
const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub struct CaptureOptions {
    pub serial: Option<String>,
    pub camera_id: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub codec: String,
    pub audio: bool,
    pub audio_output_device: Option<String>,
    pub audio_gain: f32,
    pub audio_muted: bool,
    pub decoder_backend: DecoderBackend,
    pub hardware_decode: bool,
    pub camera_zoom: f32,
    pub camera_torch: bool,
    pub camera_high_speed: bool,
    pub tool_paths: ToolPaths,
}

impl CaptureOptions {
    pub fn from_config(cfg: &AppConfig) -> Result<Self> {
        Self::from_config_cancellable(cfg, None)
    }

    pub fn from_config_cancellable(cfg: &AppConfig, cancel: Option<&AtomicBool>) -> Result<Self> {
        cfg.validate()?;
        Ok(Self {
            serial: cfg.device_serial.clone(),
            camera_id: cfg.camera_id.clone(),
            width: cfg.width,
            height: cfg.height,
            fps: cfg.fps,
            bitrate: cfg.bitrate,
            codec: cfg.codec.clone(),
            audio: cfg.audio,
            audio_output_device: cfg.audio_output_device.clone(),
            audio_gain: cfg.audio_gain,
            audio_muted: cfg.audio_muted,
            decoder_backend: cfg.decoder_backend,
            hardware_decode: cfg.hardware_decode,
            camera_zoom: cfg.camera_zoom,
            camera_torch: cfg.camera_torch,
            camera_high_speed: cfg.camera_high_speed,
            tool_paths: discover_tools_cancellable(cfg, cancel)?,
        })
    }
}

fn connect_secondary(
    tunnel: &AdbTunnel,
    server: &mut ScrcpyServerProcess,
    cancel: &AtomicBool,
    name: &str,
) -> Result<TcpStream> {
    let deadline = Instant::now() + TIMEOUT;
    while Instant::now() < deadline {
        check_cancel(Some(cancel))?;
        server.check_running()?;
        match &tunnel.mode {
            TunnelMode::Reverse(listener) => match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            },
            TunnelMode::Forward(port) => {
                // Only the first socket (video) receives a dummy byte in forward mode.
                let address = (Ipv4Addr::LOCALHOST, *port).into();
                if let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(100))
                {
                    return Ok(stream);
                }
            }
        }
        thread::sleep(Duration::from_millis(40));
    }
    Err(server.diagnostics.error().unwrap_or_else(|| {
        CamBridgeError::Adb(format!("timed out waiting for scrcpy {name} socket"))
    }))
}

fn connect(
    tunnel: &AdbTunnel,
    server: &mut ScrcpyServerProcess,
    cancel: &AtomicBool,
) -> Result<TcpStream> {
    let deadline = Instant::now() + TIMEOUT;
    if let TunnelMode::Reverse(listener) = &tunnel.mode {
        listener.set_nonblocking(true)?;
    }
    while Instant::now() < deadline {
        check_cancel(Some(cancel))?;
        server.check_running()?;
        match &tunnel.mode {
            TunnelMode::Reverse(listener) => match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            },
            TunnelMode::Forward(port) => {
                // adb accepts TCP even before the remote socket exists. Only
                // commit to the connection when the server's dummy byte arrives.
                let address = (Ipv4Addr::LOCALHOST, *port).into();
                if let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(100))
                {
                    check_cancel(Some(cancel))?;
                    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
                    if matches!(stream.peek(&mut [0]), Ok(1)) {
                        return Ok(stream);
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(40));
    }
    Err(server
        .diagnostics
        .error()
        .unwrap_or_else(|| CamBridgeError::Adb("timed out waiting for scrcpy video socket".into())))
}

// On Windows, shutdown on a cloned socket can leave an in-progress recv
// blocked until its timeout. Retry short reads here, inside read_exact, so a
// pause in the middle of a header or payload never loses framing.
struct VideoSocket<F> {
    stream: TcpStream,
    stopped: F,
    deadline: Option<Instant>,
}

impl<F: Fn() -> bool> VideoSocket<F> {
    fn new(stream: TcpStream, stopped: F) -> io::Result<Self> {
        stream.set_read_timeout(Some(Duration::from_millis(100)))?;
        Ok(Self {
            stream,
            stopped,
            deadline: None,
        })
    }
}

impl<F: Fn() -> bool> Read for VideoSocket<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let deadline = self.deadline.unwrap_or_else(|| Instant::now() + TIMEOUT);
        while !(self.stopped)() {
            if Instant::now() >= deadline {
                return Err(ErrorKind::TimedOut.into());
            }
            match self.stream.read(buf) {
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    continue;
                }
                result => return result,
            }
        }
        Ok(0)
    }
}

fn pump(mut demux: ScrcpyVideoDemuxer<impl Read>, decoder: &mut ActiveDecoder) -> Result<()> {
    let mut merger = H264ConfigMerger::default();
    while let Some(event) = demux.next_event()? {
        match event {
            DemuxEvent::SessionChanged { width, height, .. } => {
                decoder.reconfigure(width, height)?;
                merger = H264ConfigMerger::default();
            }
            DemuxEvent::Packet(packet) => {
                decoder
                    .stats()
                    .packets_received
                    .fetch_add(1, Ordering::Relaxed);
                let (pts, key) = (packet.pts_us, packet.is_keyframe);
                if let Some(data) = merger.merge(packet) {
                    decoder.push_packet(&data, Some(pts), key)?;
                }
            }
        }
    }
    Err(CamBridgeError::DeviceUnavailable(
        "scrcpy video socket closed".into(),
    ))
}

fn create_decoder(opts: &CaptureOptions, width: u32, height: u32) -> Result<ActiveDecoder> {
    let ffmpeg_available =
        !opts.tool_paths.ffmpeg.as_os_str().is_empty() && opts.tool_paths.ffmpeg.is_file();
    match opts.decoder_backend {
        DecoderBackend::MediaFoundation => Ok(ActiveDecoder::MediaFoundation(
            MediaFoundationDecoder::new(width, height)?,
        )),
        DecoderBackend::Auto => match MediaFoundationDecoder::new(width, height) {
            Ok(mf) => Ok(ActiveDecoder::MediaFoundation(mf)),
            Err(mf_err) => {
                if ffmpeg_available {
                    tracing::warn!(
                        "Media Foundation H.264 decoder unavailable ({mf_err}); falling back to FFmpeg"
                    );
                    Ok(ActiveDecoder::Ffmpeg(
                        FfmpegPipeDecoder::new_with_hardware_decode(
                            &opts.tool_paths.ffmpeg,
                            width,
                            height,
                            opts.hardware_decode,
                        )?,
                    ))
                } else {
                    Err(mf_err)
                }
            }
        },
        DecoderBackend::Ffmpeg => {
            if !ffmpeg_available {
                return Err(CamBridgeError::ToolNotFound {
                    tool: "ffmpeg.exe".into(),
                    hint: "Set FFMPEG to the full file path or add its directory to PATH".into(),
                });
            }
            Ok(ActiveDecoder::Ffmpeg(
                FfmpegPipeDecoder::new_with_hardware_decode(
                    &opts.tool_paths.ffmpeg,
                    width,
                    height,
                    opts.hardware_decode,
                )?,
            ))
        }
    }
}

struct AudioSocket<F> {
    stream: TcpStream,
    stopped: F,
    deadline: Option<Instant>,
}

impl<F: Fn() -> bool> AudioSocket<F> {
    fn new(stream: TcpStream, stopped: F, deadline: Option<Instant>) -> io::Result<Self> {
        stream.set_read_timeout(Some(Duration::from_millis(100)))?;
        Ok(Self {
            stream,
            stopped,
            deadline,
        })
    }
}

impl<F: Fn() -> bool> Read for AudioSocket<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while !(self.stopped)() {
            if let Some(deadline) = self.deadline
                && Instant::now() >= deadline
            {
                return Err(ErrorKind::TimedOut.into());
            }
            match self.stream.read(buf) {
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    continue;
                }
                result => return result,
            }
        }
        Ok(0)
    }
}

fn run_audio_worker(
    stream: TcpStream,
    stopped: Arc<DecoderControl>,
    output_device: Option<String>,
    controls: Arc<AudioControls>,
) {
    let stop_flag = stopped.clone();
    let Ok(socket) = AudioSocket::new(
        stream,
        move || stop_flag.is_stopped(),
        Some(Instant::now() + TIMEOUT),
    ) else {
        tracing::warn!("failed to configure scrcpy audio socket timeout");
        return;
    };
    let mut demux = ScrcpyAudioDemuxer::new(BufReader::new(socket));
    match demux.handshake() {
        Ok(AudioHandshake::Raw) => {}
        Ok(AudioHandshake::Disabled) => {
            tracing::warn!("scrcpy audio stream disabled on device; continuing video only");
            return;
        }
        Ok(AudioHandshake::ConfigError) => {
            tracing::warn!("scrcpy audio configuration error on device; continuing video only");
            return;
        }
        Err(e) => {
            if !stopped.is_stopped() {
                tracing::warn!("scrcpy audio handshake failed ({e}); continuing video only");
            }
            return;
        }
    }

    let mut output = match WasapiOutput::open(output_device.as_deref(), controls) {
        Ok(out) => out,
        Err(e) => {
            tracing::warn!("failed to open WASAPI audio output ({e}); continuing video only");
            return;
        }
    };

    // Clear the handshake deadline so quiet microphone periods never time out.
    demux.reader_mut().get_mut().deadline = None;
    while !stopped.is_stopped() {
        match demux.next_packet() {
            Ok(Some(packet)) => {
                if packet.is_config {
                    continue;
                }
                if let Err(e) = output.write_pcm(&packet.data) {
                    if !stopped.is_stopped() {
                        tracing::warn!(
                            "WASAPI playback error ({e}); stopping audio thread cleanly"
                        );
                    }
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                if !stopped.is_stopped() {
                    tracing::warn!("scrcpy audio stream closed ({e}); continuing video only");
                }
                break;
            }
        }
    }
}

pub struct ScrcpyCaptureSession {
    control: Arc<DecoderControl>,
    control_socket: Arc<Mutex<Option<TcpStream>>>,
    audio_controls: Arc<AudioControls>,
    worker: Option<JoinHandle<()>>,
    audio_worker: Option<JoinHandle<()>>,
    pool: Arc<Nv12BufferPool>,
    frames: Arc<BoundedFrameQueue<Nv12Frame>>,
    stats: Arc<PipelineStats>,
    device_name: String,
    decoder_backend: &'static str,
    error: Arc<OnceLock<String>>,
    failure: crossbeam_channel::Receiver<CamBridgeError>,
}

impl ScrcpyCaptureSession {
    pub fn start(opts: CaptureOptions) -> Result<Self> {
        Self::start_cancellable(opts, Arc::new(AtomicBool::new(false)))
    }

    pub fn start_cancellable(opts: CaptureOptions, cancel: Arc<AtomicBool>) -> Result<Self> {
        if opts.codec != "h264" {
            return Err(CamBridgeError::InvalidConfig(
                "capture currently requires h264".into(),
            ));
        }
        let tools = &opts.tool_paths;
        let adb = AdbClient::new(&tools.adb);
        let serial = adb
            .select_device_cancellable(opts.serial.as_deref(), Some(&cancel))?
            .serial;
        let remote = adb.push_server(&serial, &tools.scrcpy_server, Some(&cancel))?;
        let scid = RandomState::new().hash_one(&serial) as u32 & 0x7fff_ffff;
        let tunnel = adb.setup_tunnel_cancellable(&serial, scid, Some(&cancel))?;
        check_cancel(Some(&cancel))?;
        let mut server =
            ScrcpyServerProcess::spawn(&adb, &serial, &opts, scid, tunnel.is_forward(), &remote)?;
        // DesktopConnection.open() accepts video -> audio (optional) -> control
        // before sending the video device metadata and session header.
        let video_socket = connect(&tunnel, &mut server, &cancel)?;
        let audio_socket = if opts.audio {
            Some(connect_secondary(&tunnel, &mut server, &cancel, "audio")?)
        } else {
            None
        };
        let control_stream = connect_secondary(&tunnel, &mut server, &cancel, "control")?;
        let _ = control_stream.set_nodelay(true);
        let _ = control_stream.set_write_timeout(Some(CONTROL_WRITE_TIMEOUT));

        let mut handshake = VideoSocket::new(video_socket, || cancel.load(Ordering::Acquire))?;
        handshake.deadline = Some(Instant::now() + TIMEOUT);
        let info = ScrcpyVideoDemuxer::new(&mut handshake)
            .handshake(tunnel.is_forward())
            .map_err(|e| {
                if cancel.load(Ordering::Acquire) {
                    return CamBridgeError::Adb("handshake cancelled".into());
                }
                server
                    .check_running()
                    .err()
                    .or_else(|| server.diagnostics.error())
                    .unwrap_or(e)
            })?;
        remote.started();
        check_cancel(Some(&cancel))?;
        if info.codec_id != CODEC_ID_H264 {
            return Err(CamBridgeError::Protocol(format!(
                "expected H.264, got {:#x}",
                info.codec_id
            )));
        }
        let mut decoder = create_decoder(&opts, info.width, info.height)?;
        let decoder_backend = decoder.backend_name();
        tracing::info!(
            backend = decoder_backend,
            width = info.width,
            height = info.height,
            audio = opts.audio,
            "selected H.264 decoder backend"
        );
        let control = decoder.control().clone();
        let control_socket = Arc::new(Mutex::new(Some(control_stream)));
        let audio_controls = Arc::new(AudioControls::new(opts.audio_gain, opts.audio_muted));
        let audio_worker = if let Some(stream) = audio_socket {
            let stopped = control.clone();
            let output_device = opts.audio_output_device.clone();
            let ac = audio_controls.clone();
            Some(
                thread::Builder::new()
                    .name("scrcpy-audio".into())
                    .spawn(move || run_audio_worker(stream, stopped, output_device, ac))?,
            )
        } else {
            None
        };

        let stopped = control.clone();
        let video = VideoSocket::new(handshake.stream, move || stopped.is_stopped())?;
        let demux = ScrcpyVideoDemuxer::new(BufReader::new(video));
        let pool = decoder.pool();
        let frames = decoder.frames().clone();
        let stats = decoder.stats().clone();
        let error = Arc::new(OnceLock::new());
        let last_error = error.clone();
        let (tx, failure) = crossbeam_channel::bounded(1);
        let worker = thread::Builder::new()
            .name("scrcpy-video".into())
            .spawn(move || {
                if let Err(e) = pump(demux, &mut decoder)
                    && !decoder.control().is_stopped()
                {
                    let error = server.diagnostics.error().unwrap_or(e);
                    let _ = last_error.set(error.to_string());
                    let _ = tx.send(error);
                }
                decoder.shutdown();
                drop(server);
                drop(tunnel);
            })?;
        Ok(Self {
            control,
            control_socket,
            audio_controls,
            worker: Some(worker),
            audio_worker,
            pool,
            frames,
            stats,
            device_name: info.device_name,
            decoder_backend,
            error,
            failure,
        })
    }

    fn send_control(&self, bytes: &[u8]) -> Result<()> {
        let mut guard = self
            .control_socket
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(stream) = guard.as_mut() else {
            return Err(CamBridgeError::DeviceUnavailable(
                "scrcpy control socket closed".into(),
            ));
        };
        stream.write_all(bytes)?;
        stream.flush()?;
        Ok(())
    }

    pub fn audio_controls(&self) -> Arc<AudioControls> {
        self.audio_controls.clone()
    }

    pub fn recycle_frame(&self, frame: Nv12Frame) {
        self.pool.recycle(frame.data);
    }

    pub fn pool(&self) -> Arc<Nv12BufferPool> {
        self.pool.clone()
    }

    pub fn stats(&self) -> Arc<PipelineStats> {
        self.stats.clone()
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn decoder_backend(&self) -> &'static str {
        self.decoder_backend
    }

    pub fn active_decoder_name(&self) -> &'static str {
        match self.decoder_backend {
            "media_foundation" => "MediaFoundation",
            "ffmpeg" => "FFmpeg",
            other => other,
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.error.get().cloned()
    }
}

impl CaptureSession for ScrcpyCaptureSession {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Nv12Frame>> {
        let frame = self.frames.pop_timeout(timeout);
        // Report the terminal error without blocking the caller on adb cleanup.
        if frame.is_none()
            && let Ok(e) = self.failure.try_recv()
        {
            return Err(e);
        }
        if frame.is_none() && self.frames.is_closed() && self.worker.is_some() {
            return Err(CamBridgeError::DeviceUnavailable(
                self.last_error()
                    .unwrap_or_else(|| "capture worker stopped".into()),
            ));
        }
        Ok(frame)
    }

    fn recycle_frame(&self, frame: Nv12Frame) {
        ScrcpyCaptureSession::recycle_frame(self, frame);
    }

    fn decoder_name(&self) -> &'static str {
        self.active_decoder_name()
    }

    fn set_torch(&self, enabled: bool) -> Result<()> {
        self.send_control(&encode_set_torch(enabled))
    }

    fn zoom_in(&self) -> Result<()> {
        self.send_control(&encode_zoom_in())
    }

    fn zoom_out(&self) -> Result<()> {
        self.send_control(&encode_zoom_out())
    }

    fn set_audio_gain(&self, gain: f32) {
        self.audio_controls.set_gain(gain);
    }

    fn set_audio_muted(&self, muted: bool) {
        self.audio_controls.set_muted(muted);
    }

    fn stop(&mut self) {
        self.control.cancel();
        if let Some(stream) = self
            .control_socket
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("capture worker panicked");
        }
        if let Some(audio_worker) = self.audio_worker.take()
            && audio_worker.join().is_err()
        {
            tracing::error!("audio worker panicked");
        }
        self.frames.clear();
        self.pool.clear();
    }
}

impl Drop for ScrcpyCaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn cancellation_interrupts_partial_handshake() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stream = listener.accept().unwrap().0;
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        sender.write_all(b"partial name").unwrap();
        let worker = thread::spawn(move || {
            let socket = VideoSocket::new(stream, || stop.load(Ordering::Acquire)).unwrap();
            ScrcpyVideoDemuxer::new(socket).handshake(false)
        });
        thread::sleep(Duration::from_millis(40));
        let now = Instant::now();
        cancel.store(true, Ordering::Release);
        assert!(worker.join().unwrap().is_err());
        assert!(now.elapsed() < Duration::from_millis(400));
    }

    #[test]
    fn paused_packet_resumes_and_idle_read_cancels() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let control = Arc::new(DecoderControl::default());
        let stopped = control.clone();
        let socket =
            VideoSocket::new(listener.accept().unwrap().0, move || stopped.is_stopped()).unwrap();
        let mut demux = ScrcpyVideoDemuxer::new(socket);
        sender.write_all(&[0x80, 0, 0]).unwrap();
        let worker = thread::spawn(move || {
            let event = demux.next_event().unwrap();
            (event, demux)
        });
        thread::sleep(Duration::from_millis(250));
        sender.write_all(&[1, 0, 0, 0, 8, 0, 0, 0, 4]).unwrap();
        let (event, mut demux) = worker.join().unwrap();
        assert_eq!(
            event,
            Some(DemuxEvent::SessionChanged {
                width: 8,
                height: 4,
                client_resized: true
            })
        );
        let worker = thread::spawn(move || demux.next_event());
        thread::sleep(Duration::from_millis(30));
        control.cancel();
        let start = Instant::now();
        assert_eq!(worker.join().unwrap().unwrap(), None);
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
