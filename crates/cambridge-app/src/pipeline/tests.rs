use super::*;
use cambridge_core::{Resolution, Rotation};

#[test]
fn preview_requires_toggle_and_visibility_and_keeps_latest() {
    let engine = BridgeEngine::new(AppConfig::default());
    let mut scratch = None;
    let mut last_preview = None;
    let mut frame = Nv12Frame::new_zeroed(16, 16, 0, 1).unwrap();
    // Invalid input would fail inside nv12_to_rgba_downscaled if the inactive tap did any work.
    let mut invalid = frame.clone();
    invalid.data.clear();
    engine.set_preview_active(true);
    engine
        .shared
        .publish_preview(&invalid, &mut scratch, &mut last_preview)
        .unwrap();
    assert!(scratch.is_none());
    let mut cfg = engine.config();
    cfg.preview = true;
    engine.set_config(cfg).unwrap();
    engine
        .shared
        .publish_preview(&invalid, &mut scratch, &mut last_preview)
        .unwrap();
    assert!(engine.take_preview_frame().is_none());
    engine.set_preview_active(true);
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();
    frame.sequence += 1;
    // Reset throttle timestamp so we exercise slot replacement immediately.
    last_preview = None;
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();
    assert_eq!(scratch.as_ref().unwrap().sequence, 1);
    assert_eq!(engine.take_preview_frame().unwrap().sequence, 2);
    assert!(engine.take_preview_frame().is_none());
    last_preview = None;
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();
    engine.set_preview_active(false);
    assert!(engine.take_preview_frame().is_none());
    engine
        .shared
        .publish_preview(&invalid, &mut scratch, &mut last_preview)
        .unwrap();
}

#[test]
fn preview_downscales_to_640x360_throttles_15fps_and_expires_lease() {
    use crate::preview_shm::PreviewShmReader;

    let shm_name = format!(r"Local\CamBridge-Preview-pipe-test-{}", std::process::id());
    let writer = PreviewShmWriter::create_with_name(&shm_name).unwrap();
    let mut reader = PreviewShmReader::open_with_name(&shm_name).unwrap();

    let cfg = AppConfig {
        preview: true,
        ..Default::default()
    };
    let engine = BridgeEngine::new(cfg);
    engine.attach_preview_shm(writer);
    engine.set_preview_active(true);
    assert!(reader.is_active());

    let mut scratch = None;
    let mut last_preview = None;
    let mut frame = Nv12Frame::new_zeroed(1920, 1080, 0, 1).unwrap();
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();

    let mut shm_frame = RgbaFrame {
        width: 0,
        height: 0,
        sequence: 0,
        data: Vec::new(),
    };
    assert!(reader.read_into(&mut shm_frame));
    assert_eq!((shm_frame.width, shm_frame.height), (640, 360));
    assert_eq!(shm_frame.data.len(), 640 * 360 * 4);
    let taken = engine.take_preview_frame().unwrap();
    assert_eq!((taken.width, taken.height, taken.sequence), (640, 360, 1));

    // Immediate next frame must be throttled (< 66 ms).
    frame.sequence = 2;
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();
    assert!(engine.take_preview_frame().is_none());
    assert!(!reader.read_into(&mut shm_frame));

    // After 70 ms the next frame passes the 15 FPS gate.
    thread::sleep(Duration::from_millis(75));
    frame.sequence = 3;
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();
    assert_eq!(engine.take_preview_frame().unwrap().sequence, 3);
    assert!(reader.read_into(&mut shm_frame));

    // Expire preview lease: subsequent publish must skip and deactivate SHM.
    engine.shared.preview_lease_until_ms.store(0, Release);
    thread::sleep(Duration::from_millis(75));
    frame.sequence = 4;
    engine
        .shared
        .publish_preview(&frame, &mut scratch, &mut last_preview)
        .unwrap();
    assert!(engine.take_preview_frame().is_none());
    assert!(!reader.is_active());
    assert!(!engine.shared.preview_active.load(Acquire));
}

#[test]
fn validates_before_replacing_config_and_updates_live_transform() {
    let engine = BridgeEngine::new(AppConfig::default());
    let mut cfg = engine.config();
    cfg.transform.mirror_horizontal = true;
    cfg.fps = 0;
    assert!(engine.set_config(cfg.clone()).is_err());
    assert_eq!(engine.config(), AppConfig::default());
    cfg.fps = 24;
    engine.set_config(cfg.clone()).unwrap();
    assert_eq!(*lock(&engine.shared.transform), cfg.transform);
    cfg.transform.rotation = Rotation::Deg90;
    engine.update_transform(cfg.transform);
    assert_eq!(engine.config(), cfg);
    assert_eq!(*lock(&engine.shared.transform), cfg.transform);
}

#[test]
fn stop_wakes_and_joins_worker_and_is_idempotent() {
    let engine = BridgeEngine::new(AppConfig::default());
    let shared = engine.shared.clone();
    *lock(&shared.state) = PipelineState::Starting;
    *lock(&engine.worker) = Some(thread::spawn(move || {
        while !shared.stop.load(Acquire) {
            thread::park();
        }
        shared.logs.info("done");
    }));
    engine.start().unwrap();
    engine.stop();
    engine.stop();
    assert_eq!(engine.state(), PipelineState::Stopped);
    assert!(lock(&engine.worker).is_none());
    assert_eq!(engine.logs().snapshot()[0].message, "done");
}

#[test]
fn stop_cancels_sleeping_adb_in_under_400_ms() {
    let dir = std::env::temp_dir().join(format!("cambridge-stop-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let adb = dir.join("adb.cmd");
    let ready = dir.join("ready");
    // The nested sleeper inherits the pipes from cmd.exe. Waiting for pipe EOF
    // instead of joining bounded readers would still take the full 1.5 seconds.
    std::fs::write(&adb, r#"@echo off
set "FAKE_ADB_MARK=%~dp0ready"
powershell.exe -NoProfile -NonInteractive -Command "[IO.File]::WriteAllText($env:FAKE_ADB_MARK,'ready'); Start-Sleep -Milliseconds 1500"
"#).unwrap();
    let engine = BridgeEngine::new(AppConfig {
        adb_path: Some(adb.clone()),
        scrcpy_server_path: Some(adb.clone()),
        ffmpeg_path: Some(adb.clone()),
        ..Default::default()
    });
    engine.start().unwrap();
    let start = Instant::now();
    while !ready.exists() && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(10));
    }
    let started = ready.exists();
    let stop = Instant::now();
    engine.stop();
    let elapsed = stop.elapsed();
    eprintln!("BridgeEngine::stop with sleeping adb took {elapsed:?}");
    let _ = std::fs::remove_file(ready);
    std::fs::remove_file(adb).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert!(
        started,
        "fake adb did not start: {:?}",
        engine.logs().snapshot()
    );
    assert_eq!(engine.state(), PipelineState::Stopped);
    assert!(
        elapsed < Duration::from_millis(400),
        "stop took {elapsed:?}"
    );
}

struct Source {
    frames: std::vec::IntoIter<Nv12Frame>,
    recycled: Arc<std::sync::atomic::AtomicUsize>,
}

impl Source {
    fn new(count: usize) -> Self {
        let mut frame = Nv12Frame::new_zeroed(16, 16, 0, 0).unwrap();
        frame.data[0] = 200;
        Self {
            frames: vec![frame; count].into_iter(),
            recycled: Arc::default(),
        }
    }
}

impl CaptureSession for Source {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Nv12Frame>> {
        let next = self.frames.next();
        if next.is_none() {
            thread::sleep(timeout);
        }
        Ok(next)
    }
    fn recycle_frame(&self, _frame: Nv12Frame) {
        self.recycled.fetch_add(1, Relaxed);
    }
    fn stop(&mut self) {}
}

struct Sink<'a> {
    engine: &'a BridgeEngine,
    writes: usize,
    first_buffer: Option<usize>,
    reject: bool,
    closed: bool,
}

fn running() -> PipelineState {
    PipelineState::Running {
        device_label: "test".into(),
        camera_id: "test".into(),
        resolution: Resolution::new(16, 16),
    }
}

impl<'a> Sink<'a> {
    fn new(engine: &'a BridgeEngine, source: &Source) -> Self {
        *lock(&engine.shared.state) = PipelineState::Starting;
        Self {
            engine,
            writes: 0,
            first_buffer: source
                .frames
                .as_slice()
                .first()
                .map(|f| f.data.as_ptr() as usize),
            reject: false,
            closed: false,
        }
    }
}
impl VirtualCameraSink for Sink<'_> {
    fn resolution(&self) -> Resolution {
        Resolution::new(16, 16)
    }
    fn fps(&self) -> u32 {
        30
    }
    fn write_nv12(&mut self, frame: &Nv12Frame) -> Result<()> {
        if self.writes == 0 {
            assert_eq!(self.engine.state(), PipelineState::Starting);
            assert_eq!(Some(frame.data.as_ptr() as usize), self.first_buffer);
            if self.reject {
                return Err(CamBridgeError::VirtualCamera("write failed".into()));
            }
            assert_eq!(frame.data[0], 200);
            self.engine.update_transform(TransformConfig {
                mirror_horizontal: true,
                ..Default::default()
            });
        } else {
            assert_eq!(self.engine.state(), running());
            assert_eq!(frame.data[15], 200);
            self.engine.shared.stop.store(true, Release);
        }
        self.writes += 1;
        Ok(())
    }
    fn close(&mut self) {
        self.closed = true;
    }
}

#[test]
fn pump_borrows_identity_frame_then_runs_and_applies_live_transform() {
    let engine = BridgeEngine::new(AppConfig::default());
    let input = PipelineStats::default();
    input.packets_received.store(4, Relaxed);
    input.frames_decoded.store(3, Relaxed);
    input.frames_dropped.store(1, Relaxed);
    engine.shared.stats.frames_decoded.store(10, Relaxed);
    let mut attempt = 3;
    let mut source = Source::new(2);
    let mut sink = Sink::new(&engine, &source);
    engine
        .shared
        .pump(&mut source, &input, &mut sink, &mut attempt, running())
        .unwrap();
    assert!(sink.closed);
    let stats = engine.stats();
    assert_eq!(attempt, 0);
    assert_eq!(stats.packets_received, 4);
    assert_eq!(stats.frames_written, 2);
    assert_eq!(stats.frames_decoded, 13);
    assert_eq!(stats.frames_dropped, 1);
    assert_eq!((stats.current_width, stats.current_height), (16, 16));
    assert_eq!(source.recycled.load(Relaxed), 2);
    assert!(engine.take_preview_frame().is_none());
}

#[test]
fn failed_first_write_closes_sink_without_reporting_running() {
    let engine = BridgeEngine::new(AppConfig::default());
    let mut source = Source::new(1);
    let mut sink = Sink::new(&engine, &source);
    sink.reject = true;
    let result = engine.shared.pump(
        &mut source,
        &PipelineStats::default(),
        &mut sink,
        &mut 0,
        running(),
    );
    assert!(matches!(result, Err(CamBridgeError::VirtualCamera(_))));
    assert_eq!(engine.state(), PipelineState::Starting);
    assert_eq!(engine.stats().frames_written, 0);
    assert_eq!(source.recycled.load(Relaxed), 1);
    assert!(sink.closed);
}

#[test]
fn missing_first_frame_closes_sink_after_eight_seconds_without_running() {
    let engine = BridgeEngine::new(AppConfig::default());
    let mut source = Source::new(0);
    let mut sink = Sink::new(&engine, &source);
    let start = Instant::now();
    let result = engine.shared.pump(
        &mut source,
        &PipelineStats::default(),
        &mut sink,
        &mut 0,
        running(),
    );
    assert!(matches!(result, Err(CamBridgeError::Decoder(message)) if message.contains("8 秒")));
    assert!(start.elapsed() >= Duration::from_secs(8));
    assert_eq!(engine.state(), PipelineState::Starting);
    assert_eq!(sink.writes, 0);
    assert!(sink.closed);
}

#[test]
fn stalled_stream_closes_sink_after_four_seconds() {
    let engine = BridgeEngine::new(AppConfig::default());
    let mut source = Source::new(1);
    let mut sink = Sink::new(&engine, &source);
    let start = Instant::now();
    let result = engine.shared.pump(
        &mut source,
        &PipelineStats::default(),
        &mut sink,
        &mut 0,
        running(),
    );
    assert!(matches!(result, Err(CamBridgeError::Decoder(message)) if message.contains("4 秒")));
    assert!((Duration::from_secs(4)..Duration::from_secs(6)).contains(&start.elapsed()));
    assert_eq!(sink.writes, 1);
    assert!(sink.closed);
}
