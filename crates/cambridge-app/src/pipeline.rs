use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cambridge_core::{
    AndroidDevice, AppConfig, AppStatus, AudioOutputDevice, CamBridgeError, CameraInfo,
    CaptureSession, LogBuffer, Nv12Frame, PipelineState, PipelineStats, PipelineStatsSnapshot,
    Result, RgbaFrame, TransformConfig, VirtualCameraSink,
};
use cambridge_scrcpy::{
    AdbClient, CaptureOptions, ScrcpyCaptureSession, find_adb, list_audio_output_devices,
};
use cambridge_vcam::{
    Nv12Processor, ObsVirtualCamera, is_obs_virtual_camera_installed, is_virtual_camera_busy,
    nv12_to_rgba_downscaled,
};
use crossbeam_channel::{Receiver, Sender, bounded};

use crate::diagnostics::camera_tools;

pub const MAX_PREVIEW_WIDTH: u32 = 640;
pub const MAX_PREVIEW_HEIGHT: u32 = 360;

const POLL: Duration = Duration::from_millis(100);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(8);
const STALL_TIMEOUT: Duration = Duration::from_secs(4);
const PREVIEW_MIN_INTERVAL: Duration = Duration::from_millis(66);
const PREVIEW_LEASE_DURATION: Duration = Duration::from_secs(3);

const LIVE_CONTROL_CAPACITY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
enum LiveControl {
    SetTorch(bool),
    ZoomIn,
    ZoomOut,
    SetAudioGain(f32),
    SetAudioMuted(bool),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Share via Arc. Lifecycle calls are serialized, independently of status and preview reads.
pub struct BridgeEngine {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    config: Mutex<AppConfig>,
    transform: Mutex<TransformConfig>,
    state: Mutex<PipelineState>,
    active_decoder: Mutex<Option<String>>,
    stats: Arc<PipelineStats>,
    logs: LogBuffer,
    preview: Mutex<Option<RgbaFrame>>,
    preview_active: AtomicBool,
    preview_epoch: Instant,
    preview_lease_until_ms: AtomicU64,
    control_tx: Sender<LiveControl>,
    control_rx: Receiver<LiveControl>,
    stop: Arc<AtomicBool>,
}

impl BridgeEngine {
    pub fn new(config: AppConfig) -> Self {
        let (control_tx, control_rx) = bounded(LIVE_CONTROL_CAPACITY);
        Self {
            shared: Arc::new(Shared {
                transform: Mutex::new(config.transform),
                config: Mutex::new(config),
                state: Mutex::default(),
                active_decoder: Mutex::default(),
                stats: Arc::default(),
                logs: LogBuffer::new(256),
                preview: Mutex::default(),
                preview_active: AtomicBool::new(false),
                preview_epoch: Instant::now(),
                preview_lease_until_ms: AtomicU64::new(0),
                control_tx,
                control_rx,
                stop: Arc::default(),
            }),
            worker: Mutex::default(),
        }
    }

    pub fn start(&self) -> Result<()> {
        let mut worker = lock(&self.worker);
        if worker.as_ref().is_some_and(|w| !w.is_finished()) && self.state().is_active() {
            return Ok(());
        }
        self.launch(&mut worker)
    }

    fn launch(&self, worker: &mut Option<JoinHandle<()>>) -> Result<()> {
        self.join(worker);
        self.config().validate()?;
        let shared = self.shared.clone();
        shared.stop.store(false, Release);
        shared.stats.reset();
        shared.stats.reconnect_count.store(0, Relaxed);
        shared.stats.current_width.store(0, Relaxed);
        shared.stats.current_height.store(0, Relaxed);
        *lock(&shared.state) = PipelineState::Starting;
        let result = thread::Builder::new()
            .name("cambridge-video".into())
            .spawn(move || {
                if std::panic::catch_unwind(|| shared.run()).is_err() {
                    shared.clear_live_data();
                    shared.fail("视频线程异常退出，请重新连接".into());
                }
            });
        match result {
            Ok(handle) => {
                *worker = Some(handle);
                Ok(())
            }
            Err(e) => {
                self.shared.fail(e.to_string());
                Err(e.into())
            }
        }
    }

    fn join(&self, worker: &mut Option<JoinHandle<()>>) {
        if let Some(handle) = worker.take() {
            self.request_stop();
            handle.thread().unpark();
            if handle.join().is_err() {
                self.shared.logs.error("视频线程异常退出");
            }
            self.shared.clear_live_data();
            *lock(&self.shared.state) = PipelineState::Stopped;
            self.shared.logs.info("视频桥接已停止");
        }
    }

    /// Signal shutdown without waiting for device cleanup on the calling thread.
    /// Follow with stop() to wake and join the worker.
    pub fn request_stop(&self) {
        self.shared.stop.store(true, Release);
    }

    pub fn stop(&self) {
        self.join(&mut lock(&self.worker));
    }

    pub fn reconnect(&self) -> Result<()> {
        self.launch(&mut lock(&self.worker))
    }

    pub fn config(&self) -> AppConfig {
        lock(&self.shared.config).clone()
    }

    /// Capture settings apply on the next connection. Transforms apply immediately.
    pub fn set_config(&self, cfg: AppConfig) -> Result<()> {
        cfg.validate()?;
        let mut current = lock(&self.shared.config);
        *lock(&self.shared.transform) = cfg.transform;
        if !cfg.preview {
            self.shared.enable_preview(false);
        }
        *current = cfg;
        Ok(())
    }

    pub fn update_transform(&self, transform: TransformConfig) {
        let mut cfg = lock(&self.shared.config);
        cfg.transform = transform;
        *lock(&self.shared.transform) = transform;
    }

    pub fn set_torch_live(&self, enabled: bool) {
        lock(&self.shared.config).camera_torch = enabled;
        self.shared
            .send_live_control(LiveControl::SetTorch(enabled));
    }

    pub fn zoom_in_live(&self) {
        self.shared.send_live_control(LiveControl::ZoomIn);
    }

    pub fn zoom_out_live(&self) {
        self.shared.send_live_control(LiveControl::ZoomOut);
    }

    pub fn set_audio_gain_live(&self, gain: f32) {
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            1.0
        };
        lock(&self.shared.config).audio_gain = clamped;
        self.shared
            .send_live_control(LiveControl::SetAudioGain(clamped));
    }

    pub fn set_audio_muted_live(&self, muted: bool) {
        lock(&self.shared.config).audio_muted = muted;
        self.shared
            .send_live_control(LiveControl::SetAudioMuted(muted));
    }

    pub fn list_audio_outputs(&self) -> Result<Vec<AudioOutputDevice>> {
        list_audio_output_devices()
    }

    /// Pass false whenever the window is hidden or minimized. The config toggle also gates preview.
    pub fn set_preview_active(&self, active: bool) {
        let cfg = lock(&self.shared.config);
        self.shared.enable_preview(active && cfg.preview);
    }

    pub fn take_preview_frame(&self) -> Option<RgbaFrame> {
        if self.shared.preview_active.load(Acquire) {
            let until = self
                .shared
                .now_ms()
                .saturating_add(PREVIEW_LEASE_DURATION.as_millis() as u64);
            self.shared.preview_lease_until_ms.store(until, Release);
        }
        lock(&self.shared.preview).take()
    }

    pub fn state(&self) -> PipelineState {
        lock(&self.shared.state).clone()
    }

    pub fn stats(&self) -> PipelineStatsSnapshot {
        self.shared.stats.snapshot()
    }

    pub fn status(&self) -> AppStatus {
        AppStatus {
            state: self.state(),
            stats: self.stats(),
            config: self.config(),
            vcam_installed: is_obs_virtual_camera_installed(),
            active_decoder: lock(&self.shared.active_decoder).clone(),
        }
    }

    pub fn logs(&self) -> LogBuffer {
        self.shared.logs.clone()
    }

    pub fn list_devices(&self) -> Result<Vec<AndroidDevice>> {
        self.list_devices_cancellable(None)
    }

    pub fn list_devices_cancellable(
        &self,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<AndroidDevice>> {
        AdbClient::new(find_adb(&self.config())?).list_devices_cancellable(cancel)
    }

    pub fn list_cameras(&self, serial: Option<&str>) -> Result<Vec<CameraInfo>> {
        self.list_cameras_cancellable(serial, None)
    }

    pub fn list_cameras_cancellable(
        &self,
        serial: Option<&str>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<CameraInfo>> {
        let cfg = self.config();
        let tools = camera_tools(&cfg, cancel)?;
        let adb = AdbClient::new(&tools.adb);
        let device =
            adb.select_device_cancellable(serial.or(cfg.device_serial.as_deref()), cancel)?;
        cambridge_scrcpy::server::list_cameras_cancellable(&adb, &tools, &device.serial, cancel)
    }

    /// Switch a USB-connected Android device's `adbd` to TCP/IP mode and connect wirelessly.
    pub fn enable_wireless_from_usb(&self, serial: Option<&str>, port: u16) -> Result<String> {
        let adb = AdbClient::new(find_adb(&self.config())?);
        let usb_serial = match serial.filter(|s| !s.trim().is_empty()) {
            Some(s) => adb.select_device(Some(s))?.serial,
            None => {
                let devices = adb.list_devices()?;
                devices
                    .iter()
                    .find(|d| d.state.is_ready() && !d.serial.contains(':'))
                    .map(|d| d.serial.clone())
                    .ok_or_else(|| {
                        CamBridgeError::DeviceUnavailable(
                            "未找到通过 USB 连接的在线设备，请先插上 USB 数据线并允许 USB 调试"
                                .into(),
                        )
                    })?
            }
        };
        let addr = adb.enable_wireless_from_usb(&usb_serial, port)?;
        self.shared
            .logs
            .info(format!("已开启并连接无线 ADB：{addr}"));
        Ok(addr)
    }

    pub fn connect_wireless(&self, target: &str) -> Result<String> {
        let adb = AdbClient::new(find_adb(&self.config())?);
        let addr = adb.connect_wireless(target)?;
        self.shared.logs.info(format!("已连接无线 ADB：{addr}"));
        Ok(addr)
    }

    pub fn disconnect_wireless(&self, target: &str) -> Result<()> {
        let adb = AdbClient::new(find_adb(&self.config())?);
        adb.disconnect_wireless(target)?;
        self.shared.logs.info(format!("已断开无线 ADB：{target}"));
        Ok(())
    }
}

impl Drop for BridgeEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.preview_epoch.elapsed().as_millis() as u64
    }

    fn enable_preview(&self, active: bool) {
        if active {
            let until = self
                .now_ms()
                .saturating_add(PREVIEW_LEASE_DURATION.as_millis() as u64);
            self.preview_lease_until_ms.store(until, Release);
            self.preview_active.store(true, Release);
        } else {
            self.preview_active.store(false, Release);
            self.preview_lease_until_ms.store(0, Release);
            *lock(&self.preview) = None;
        }
    }

    fn preview_enabled_now(&self) -> bool {
        if !self.preview_active.load(Acquire) {
            return false;
        }
        let until = self.preview_lease_until_ms.load(Acquire);
        if self.now_ms() >= until {
            self.enable_preview(false);
            return false;
        }
        true
    }

    fn publish_preview(
        &self,
        frame: &Nv12Frame,
        scratch: &mut Option<RgbaFrame>,
        last_preview: &mut Option<Instant>,
    ) -> Result<()> {
        if !self.preview_enabled_now() {
            return Ok(());
        }
        let now = Instant::now();
        if last_preview.is_some_and(|prev| now.duration_since(prev) < PREVIEW_MIN_INTERVAL) {
            return Ok(());
        }
        let rgba = scratch.get_or_insert_with(|| RgbaFrame {
            width: 0,
            height: 0,
            sequence: 0,
            data: Vec::new(),
        });
        nv12_to_rgba_downscaled(frame, MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT, rgba)?;
        *last_preview = Some(now);
        // Convert outside the lock. Recycle the previous unread buffer and
        // discard the result if the window was hidden mid-conversion.
        if let Ok(mut slot) = self.preview.try_lock()
            && self.preview_active.load(Acquire)
        {
            std::mem::swap(&mut *slot, scratch);
        }
        Ok(())
    }

    fn send_live_control(&self, ctrl: LiveControl) {
        if self.control_tx.try_send(ctrl).is_err() {
            self.logs.warn("实时控制队列已满，已忽略本次指令");
        }
    }

    fn drain_live_controls(&self, session: &impl CaptureSession) {
        while let Ok(ctrl) = self.control_rx.try_recv() {
            match ctrl {
                LiveControl::SetTorch(enabled) => {
                    if let Err(e) = session.set_torch(enabled) {
                        self.logs.warn(format!("切换补光灯失败：{e}"));
                    }
                }
                LiveControl::ZoomIn => {
                    if let Err(e) = session.zoom_in() {
                        self.logs.warn(format!("放大变焦失败：{e}"));
                    }
                }
                LiveControl::ZoomOut => {
                    if let Err(e) = session.zoom_out() {
                        self.logs.warn(format!("缩小变焦失败：{e}"));
                    }
                }
                LiveControl::SetAudioGain(gain) => session.set_audio_gain(gain),
                LiveControl::SetAudioMuted(muted) => session.set_audio_muted(muted),
            }
        }
    }

    fn clear_live_data(&self) {
        *lock(&self.preview) = None;
        *lock(&self.active_decoder) = None;
        while self.control_rx.try_recv().is_ok() {}
        self.stats.input_fps_milli.store(0, Relaxed);
        self.stats.output_fps_milli.store(0, Relaxed);
    }

    fn fail(&self, message: String) {
        self.logs.error(&message);
        *lock(&self.state) = PipelineState::Error { message };
    }

    fn run(&self) {
        let mut attempt = 0u32;
        while !self.stop.load(Acquire) {
            let cfg = lock(&self.config).clone();
            *lock(&self.state) = PipelineState::Starting;
            self.logs.info("正在连接手机摄像头…");
            let result = self.stream(&cfg, &mut attempt);
            self.clear_live_data();
            let Err(error) = result else { break };
            if self.stop.load(Acquire) {
                break;
            }
            let reason = match &error {
                CamBridgeError::VirtualCameraConflict => {
                    "OBS 虚拟摄像头正被占用，请先停止 OBS 或其他程序的虚拟摄像头输出".into()
                }
                CamBridgeError::DeviceUnauthorized(_) => "请在手机上允许 USB 调试".into(),
                CamBridgeError::DeviceUnavailable(detail) => {
                    format!("设备断开或离线，请检查 USB 连接（{detail}）")
                }
                _ => error.to_string(),
            };
            if !lock(&self.config).auto_reconnect
                || matches!(
                    error,
                    CamBridgeError::InvalidConfig(_)
                        | CamBridgeError::ToolNotFound { .. }
                        | CamBridgeError::VirtualCameraNotInstalled(_)
                )
            {
                self.fail(reason);
                break;
            }
            attempt = attempt.saturating_add(1);
            self.stats.reconnect_count.fetch_add(1, Relaxed);
            let delay = match attempt {
                1..=3 => attempt,
                _ => 5,
            };
            let message = format!("{reason}，{delay} 秒后重连");
            if matches!(error, CamBridgeError::VirtualCameraConflict) {
                self.logs.error(message);
            } else {
                self.logs.warn(message);
            }
            *lock(&self.state) = PipelineState::Reconnecting { attempt, reason };
            let deadline = Instant::now() + Duration::from_secs(delay.into());
            while !self.stop.load(Acquire) && Instant::now() < deadline {
                thread::park_timeout(POLL.min(deadline.saturating_duration_since(Instant::now())));
            }
        }
    }

    fn stream(&self, cfg: &AppConfig, attempt: &mut u32) -> Result<()> {
        let mut options = CaptureOptions::from_config_cancellable(cfg, Some(&self.stop))?;
        let device = AdbClient::new(&options.tool_paths.adb)
            .select_device_cancellable(options.serial.as_deref(), Some(&self.stop))?;
        options.serial = Some(device.serial.clone());
        if self.stop.load(Acquire) {
            return Ok(());
        }
        // Preflight before touching the phone, but don't hold the mapping across
        // a failed handshake and its cleanup. open() checks again atomically.
        if !is_obs_virtual_camera_installed() {
            return Err(CamBridgeError::VirtualCameraNotInstalled(
                "OBS Virtual Camera".into(),
            ));
        }
        if is_virtual_camera_busy() {
            return Err(CamBridgeError::VirtualCameraConflict);
        }
        let mut session = ScrcpyCaptureSession::start_cancellable(options, self.stop.clone())?;
        *lock(&self.active_decoder) = Some(session.decoder_name().to_string());
        let mut sink = ObsVirtualCamera::open(cfg.resolution(), cfg.fps)?;
        let source_stats = session.stats();
        let running = PipelineState::Running {
            device_label: device.display_label(),
            camera_id: cfg.camera_id.clone(),
            resolution: cfg.resolution(),
        };
        self.pump(&mut session, &source_stats, &mut sink, attempt, running)
    }

    fn pump(
        &self,
        session: &mut impl CaptureSession,
        source: &PipelineStats,
        sink: &mut impl VirtualCameraSink,
        attempt: &mut u32,
        running: PipelineState,
    ) -> Result<()> {
        let result = self.pump_frames(session, source, sink, attempt, running);
        // Publish STOPPING and release the mapping before session Drop waits on adb.
        sink.close();
        result
    }

    fn pump_frames(
        &self,
        session: &mut impl CaptureSession,
        source: &PipelineStats,
        sink: &mut impl VirtualCameraSink,
        attempt: &mut u32,
        running: PipelineState,
    ) -> Result<()> {
        *lock(&self.active_decoder) = Some(session.decoder_name().to_string());
        let target = sink.resolution();
        let mut processor = Nv12Processor::new();
        let mut output = None;
        let mut pending = Some(running);
        let mut timeout = FIRST_FRAME_TIMEOUT;
        let mut preview = None;
        let mut last_preview = None;
        let stats = &self.stats;
        // Decoder counters restart for each USB connection. Keep the run totals monotonic.
        let base = stats.snapshot();
        let mut last_sample = Instant::now();
        let mut decoded = 0;
        let mut written = base.frames_written;
        let mut last_frame = Instant::now();
        while !self.stop.load(Acquire) {
            self.drain_live_controls(session);
            let next = session.next_frame(POLL);
            if self.stop.load(Acquire) {
                break;
            }
            self.drain_live_controls(session);
            let input = source.snapshot();
            stats
                .packets_received
                .store(base.packets_received + input.packets_received, Relaxed);
            stats
                .frames_decoded
                .store(base.frames_decoded + input.frames_decoded, Relaxed);
            stats
                .frames_dropped
                .store(base.frames_dropped + input.frames_dropped, Relaxed);
            if let Some(frame) = next? {
                last_frame = Instant::now();
                let transform = *lock(&self.transform);
                let result = (|| -> Result<()> {
                    let published = if frame.width == target.width
                        && frame.height == target.height
                        && transform.is_identity()
                    {
                        &frame
                    } else {
                        let dst = match &mut output {
                            Some(dst) => dst,
                            None => output.insert(Nv12Frame::new_zeroed(
                                target.width,
                                target.height,
                                0,
                                0,
                            )?),
                        };
                        processor.process(&frame, target, transform, dst)?;
                        dst
                    };
                    sink.write_nv12(published)?;
                    // Local dequeue-to-publish time. The decoder's private clock has a different origin.
                    stats
                        .last_latency_us
                        .store(last_frame.elapsed().as_micros() as u64, Relaxed);
                    stats.current_width.store(target.width.into(), Relaxed);
                    stats.current_height.store(target.height.into(), Relaxed);
                    stats.frames_written.fetch_add(1, Relaxed);
                    if let Some(running) = pending.take() {
                        timeout = STALL_TIMEOUT;
                        self.logs.info(running.zh_label());
                        *lock(&self.state) = running;
                    }
                    *attempt = 0;
                    self.publish_preview(published, &mut preview, &mut last_preview)
                })();
                session.recycle_frame(frame);
                result?;
            } else if last_frame.elapsed() >= timeout {
                return Err(CamBridgeError::Decoder(format!(
                    "连续 {} 秒未收到视频帧",
                    timeout.as_secs()
                )));
            }
            let elapsed = last_sample.elapsed();
            if elapsed >= Duration::from_millis(500) {
                let total = stats.frames_written.load(Relaxed);
                let rate = |n: u64| (n as f64 * 1000.0 / elapsed.as_secs_f64()).round() as u64;
                stats
                    .input_fps_milli
                    .store(rate(input.frames_decoded - decoded), Relaxed);
                stats.output_fps_milli.store(rate(total - written), Relaxed);
                last_sample = Instant::now();
                decoded = input.frames_decoded;
                written = total;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
