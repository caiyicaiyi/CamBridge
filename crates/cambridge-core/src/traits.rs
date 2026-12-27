use crate::error::Result;
use crate::frame::{Nv12Frame, Resolution};

/// Sink that publishes NV12 frames to a virtual camera backend (e.g. OBS Virtual Camera SHM).
pub trait VirtualCameraSink: Send {
    fn resolution(&self) -> Resolution;
    fn fps(&self) -> u32;
    fn write_nv12(&mut self, frame: &Nv12Frame) -> Result<()>;
    fn close(&mut self);
}

/// Decodes Annex-B encoded video packets into raw NV12 frames.
pub trait VideoDecoder: Send {
    fn reconfigure(&mut self, width: u32, height: u32) -> Result<()>;
    fn push_packet(&mut self, data: &[u8], pts_us: Option<u64>, is_keyframe: bool) -> Result<()>;
    fn recv_frame(&mut self, timeout: std::time::Duration) -> Result<Option<Nv12Frame>>;
    fn shutdown(&mut self);
}

/// Headless video capture source yielding decoded NV12 frames.
pub trait CaptureSession: Send {
    fn next_frame(&mut self, timeout: std::time::Duration) -> Result<Option<Nv12Frame>>;
    fn recycle_frame(&self, _frame: Nv12Frame) {}
    fn decoder_name(&self) -> &'static str {
        "unknown"
    }
    fn set_torch(&self, _enabled: bool) -> Result<()> {
        Ok(())
    }
    fn zoom_in(&self) -> Result<()> {
        Ok(())
    }
    fn zoom_out(&self) -> Result<()> {
        Ok(())
    }
    fn set_audio_gain(&self, _gain: f32) {}
    fn set_audio_muted(&self, _muted: bool) {}
    fn stop(&mut self);
}
