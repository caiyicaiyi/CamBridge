use super::*;
use cambridge_core::{Resolution, Rotation};

#[test]
fn preview_requires_toggle_and_visibility_and_keeps_latest() {
    let engine = BridgeEngine::new(AppConfig::default());
    let mut scratch = None;
    let mut frame = Nv12Frame::new_zeroed(16, 16, 0, 1).unwrap();
    // Invalid input would fail inside nv12_to_rgba if the inactive tap did any work.
    let mut invalid = frame.clone();
    invalid.data.clear();
    engine.set_preview_active(true);
    engine
        .shared
        .publish_preview(&invalid, &mut scratch)
        .unwrap();
    assert!(scratch.is_none());
    let mut cfg = engine.config();
    cfg.preview = true;
    engine.set_config(cfg).unwrap();
    engine
        .shared
        .publish_preview(&invalid, &mut scratch)
        .unwrap();
    assert!(engine.take_preview_frame().is_none());
    engine.set_preview_active(true);
    engine.shared.publish_preview(&frame, &mut scratch).unwrap();
    frame.sequence += 1;
    engine.shared.publish_preview(&frame, &mut scratch).unwrap();
    assert_eq!(scratch.as_ref().unwrap().sequence, 1);
    assert_eq!(engine.take_preview_frame().unwrap().sequence, 2);
    assert!(engine.take_preview_frame().is_none());
    engine.shared.publish_preview(&frame, &mut scratch).unwrap();
    engine.set_preview_active(false);
    assert!(engine.take_preview_frame().is_none());
    engine
        .shared
        .publish_preview(&invalid, &mut scratch)
        .unwrap();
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

struct Source;
impl CaptureSession for Source {
    fn next_frame(&mut self, _: Duration) -> Result<Option<Nv12Frame>> {
        let mut frame = Nv12Frame::new_zeroed(16, 16, 0, 0)?;
        frame.data[0] = 200;
        Ok(Some(frame))
    }
    fn stop(&mut self) {}
}

struct Sink<'a> {
    engine: &'a BridgeEngine,
    writes: usize,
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
            assert_eq!(frame.data[0], 200);
            self.engine.update_transform(TransformConfig {
                mirror_horizontal: true,
                ..Default::default()
            });
        } else {
            assert_eq!(frame.data[15], 200);
            self.engine.shared.stop.store(true, Release);
        }
        self.writes += 1;
        Ok(())
    }
    fn close(&mut self) {}
}

#[test]
fn pump_applies_live_transform_and_preserves_reconnect_totals() {
    let engine = BridgeEngine::new(AppConfig::default());
    let input = PipelineStats::default();
    input.packets_received.store(4, Relaxed);
    input.frames_decoded.store(3, Relaxed);
    input.frames_dropped.store(1, Relaxed);
    engine.shared.stats.frames_decoded.store(10, Relaxed);
    let mut attempt = 3;
    let mut sink = Sink {
        engine: &engine,
        writes: 0,
    };
    engine
        .shared
        .pump(&mut Source, &input, &mut sink, &mut attempt)
        .unwrap();
    let stats = engine.stats();
    assert_eq!(attempt, 0);
    assert_eq!(stats.packets_received, 4);
    assert_eq!(stats.frames_written, 2);
    assert_eq!(stats.frames_decoded, 13);
    assert_eq!(stats.frames_dropped, 1);
    assert_eq!((stats.current_width, stats.current_height), (16, 16));
    assert!(engine.take_preview_frame().is_none());
}
