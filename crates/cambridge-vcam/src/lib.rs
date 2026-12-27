//! OBS Virtual Camera Windows shared memory producer and NV12 frame processing.

pub mod detect;
pub mod nv12;
pub mod shm;
pub mod test_pattern;

pub use detect::{is_obs_virtual_camera_installed, is_virtual_camera_busy};
pub use nv12::{Nv12Processor, nv12_to_rgba, nv12_to_rgba_downscaled};
pub use shm::ObsVirtualCamera;
pub use test_pattern::TestPatternGenerator;
