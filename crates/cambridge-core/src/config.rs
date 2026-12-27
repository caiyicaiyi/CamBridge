use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CamBridgeError, Result};
use crate::frame::Resolution;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rotation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    pub fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }

    pub fn next_cw(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg90,
            Self::Deg90 => Self::Deg180,
            Self::Deg180 => Self::Deg270,
            Self::Deg270 => Self::Deg0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecoderBackend {
    /// Prefer built-in Windows Media Foundation H.264 decoder; fall back to FFmpeg if unavailable.
    #[default]
    Auto,
    /// Built-in Windows Media Foundation H.264 MFT (zero external FFmpeg process).
    MediaFoundation,
    /// External `ffmpeg.exe` pipe decoder.
    Ffmpeg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaleMode {
    /// Preserve source aspect ratio with letterbox/pillarbox black bars.
    #[default]
    Fit,
    /// Preserve source aspect ratio and center-crop to fill output.
    Fill,
    /// Stretch to exact output dimensions.
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TransformConfig {
    #[serde(default)]
    pub mirror_horizontal: bool,
    #[serde(default)]
    pub rotation: Rotation,
    #[serde(default)]
    pub scale_mode: ScaleMode,
    /// Real-time software exposure offset in EV (-2.0..=+2.0, applied via Y-plane LUT).
    #[serde(default)]
    pub exposure_ev: f32,
    /// Real-time software contrast multiplier (0.5..=2.0, default 1.0, applied via Y-plane LUT).
    #[serde(default = "default_contrast")]
    pub contrast: f32,
}

fn default_contrast() -> f32 {
    1.0
}

impl Default for TransformConfig {
    fn default() -> Self {
        Self {
            mirror_horizontal: false,
            rotation: Rotation::Deg0,
            scale_mode: ScaleMode::Fit,
            exposure_ev: 0.0,
            contrast: default_contrast(),
        }
    }
}

impl TransformConfig {
    pub fn has_tone_adjustment(&self) -> bool {
        self.exposure_ev.abs() > 0.01 || (self.contrast - 1.0).abs() > 0.01
    }

    pub fn is_identity(&self) -> bool {
        !self.mirror_horizontal && self.rotation == Rotation::Deg0 && !self.has_tone_adjustment()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Optional preferred Android device serial (None = auto-select first online device).
    #[serde(default)]
    pub device_serial: Option<String>,
    /// Camera2 camera ID (string in Android CameraManager, default "0").
    #[serde(default = "default_camera_id")]
    pub camera_id: String,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_bitrate")]
    pub bitrate: u32,
    #[serde(default = "default_codec")]
    pub codec: String,
    #[serde(default)]
    pub audio: bool,
    /// Optional Windows WASAPI audio output endpoint ID (None = system default output).
    #[serde(default)]
    pub audio_output_device: Option<String>,
    /// Phone microphone output gain multiplier (0.0..=2.0, default 1.0).
    #[serde(default = "default_audio_gain")]
    pub audio_gain: f32,
    /// Mute forwarded phone microphone audio without restarting capture.
    #[serde(default)]
    pub audio_muted: bool,
    #[serde(default)]
    pub preview: bool,
    #[serde(default = "default_auto_reconnect")]
    pub auto_reconnect: bool,
    #[serde(default = "default_auto_start_on_launch")]
    pub auto_start_on_launch: bool,
    #[serde(default = "default_minimize_to_tray")]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub launch_on_startup: bool,
    /// Video decoder backend (`auto` prefers native Windows Media Foundation with FFmpeg fallback).
    #[serde(default)]
    pub decoder_backend: DecoderBackend,
    /// Opt-in D3D11VA hardware H.264 decode for FFmpeg fallback (default false keeps laptop dGPUs asleep).
    #[serde(default)]
    pub hardware_decode: bool,
    /// Camera2 zoom factor (1.0 = default; wide lenses may support 0.65..=10.0).
    #[serde(default = "default_camera_zoom")]
    pub camera_zoom: f32,
    /// Enable phone camera flash/torch while streaming.
    #[serde(default)]
    pub camera_torch: bool,
    /// Enable Camera2 high-speed capture mode (for 60/120fps on supported lenses).
    #[serde(default)]
    pub camera_high_speed: bool,
    /// Last connected wireless ADB address (`ip:port`).
    #[serde(default)]
    pub wireless_address: Option<String>,
    #[serde(default)]
    pub transform: TransformConfig,
    /// Optional explicit tool paths (discovered automatically when None).
    #[serde(default)]
    pub adb_path: Option<PathBuf>,
    #[serde(default)]
    pub scrcpy_server_path: Option<PathBuf>,
    #[serde(default)]
    pub ffmpeg_path: Option<PathBuf>,
}

fn default_camera_id() -> String {
    "0".to_string()
}

fn default_width() -> u32 {
    1920
}

fn default_height() -> u32 {
    1080
}

fn default_fps() -> u32 {
    30
}

fn default_bitrate() -> u32 {
    16_000_000
}

fn default_codec() -> String {
    "h264".to_string()
}

fn default_auto_reconnect() -> bool {
    true
}

fn default_auto_start_on_launch() -> bool {
    true
}

fn default_minimize_to_tray() -> bool {
    true
}

fn default_camera_zoom() -> f32 {
    1.0
}

fn default_audio_gain() -> f32 {
    1.0
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            device_serial: None,
            camera_id: default_camera_id(),
            width: default_width(),
            height: default_height(),
            fps: default_fps(),
            bitrate: default_bitrate(),
            codec: default_codec(),
            audio: false,
            audio_output_device: None,
            audio_gain: default_audio_gain(),
            audio_muted: false,
            preview: false,
            auto_reconnect: default_auto_reconnect(),
            auto_start_on_launch: default_auto_start_on_launch(),
            minimize_to_tray: default_minimize_to_tray(),
            launch_on_startup: false,
            decoder_backend: DecoderBackend::Auto,
            hardware_decode: false,
            camera_zoom: default_camera_zoom(),
            camera_torch: false,
            camera_high_speed: false,
            wireless_address: None,
            transform: TransformConfig::default(),
            adb_path: None,
            scrcpy_server_path: None,
            ffmpeg_path: None,
        }
    }
}

impl AppConfig {
    pub fn resolution(&self) -> Resolution {
        Resolution::new(self.width, self.height)
    }

    pub fn validate(&self) -> Result<()> {
        if self.width < 16
            || self.height < 16
            || self.width > 7680
            || self.height > 4320
            || !self.width.is_multiple_of(2)
            || !self.height.is_multiple_of(2)
        {
            return Err(CamBridgeError::InvalidConfig(format!(
                "resolution {}x{} must have even dimensions between 16x16 and 7680x4320",
                self.width, self.height
            )));
        }
        if self.fps == 0 || self.fps > 240 {
            return Err(CamBridgeError::InvalidConfig(format!(
                "fps {} out of supported range 1..=240",
                self.fps
            )));
        }
        if self.bitrate < 500_000 || self.bitrate > i32::MAX as u32 {
            return Err(CamBridgeError::InvalidConfig(format!(
                "bitrate {} out of supported range 500000..={}",
                self.bitrate,
                i32::MAX
            )));
        }
        if self.codec != "h264" {
            return Err(CamBridgeError::InvalidConfig(format!(
                "unsupported codec '{}': only 'h264' is supported",
                self.codec
            )));
        }
        if !self.audio_gain.is_finite() || !(0.0..=2.0).contains(&self.audio_gain) {
            return Err(CamBridgeError::InvalidConfig(format!(
                "audio_gain {} out of supported range 0.0..=2.0",
                self.audio_gain
            )));
        }
        if !self.transform.exposure_ev.is_finite()
            || !(-2.0..=2.0).contains(&self.transform.exposure_ev)
        {
            return Err(CamBridgeError::InvalidConfig(format!(
                "exposure_ev {} out of supported range -2.0..=2.0",
                self.transform.exposure_ev
            )));
        }
        if !self.transform.contrast.is_finite() || !(0.5..=2.0).contains(&self.transform.contrast) {
            return Err(CamBridgeError::InvalidConfig(format!(
                "contrast {} out of supported range 0.5..=2.0",
                self.transform.contrast
            )));
        }
        if self.camera_id.trim().is_empty() {
            return Err(CamBridgeError::InvalidConfig(
                "camera_id must not be empty".to_string(),
            ));
        }
        if !self.camera_zoom.is_finite() || !(0.5..=20.0).contains(&self.camera_zoom) {
            return Err(CamBridgeError::InvalidConfig(format!(
                "camera_zoom {} out of supported range 0.5..=20.0",
                self.camera_zoom
            )));
        }
        Ok(())
    }

    pub fn default_config_path() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            PathBuf::from(appdata).join("CamBridge").join("config.toml")
        } else {
            PathBuf::from("cambridge.toml")
        }
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&text)
            .map_err(|e| CamBridgeError::InvalidConfig(format!("failed to parse TOML: {e}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|e| CamBridgeError::InvalidConfig(format!("failed to serialize TOML: {e}")))?;
        std::fs::write(path, text)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_spec() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.camera_id, "0");
        assert_eq!(cfg.width, 1920);
        assert_eq!(cfg.height, 1080);
        assert_eq!(cfg.fps, 30);
        assert_eq!(cfg.bitrate, 16_000_000);
        assert_eq!(cfg.codec, "h264");
        assert!(!cfg.audio);
        assert!(!cfg.preview);
        assert!(cfg.auto_reconnect);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn config_roundtrip_toml() {
        let cfg = AppConfig {
            camera_id: "1".to_string(),
            transform: TransformConfig {
                mirror_horizontal: true,
                rotation: Rotation::Deg90,
                ..Default::default()
            },
            ..Default::default()
        };
        let serialized = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: AppConfig = toml::from_str(&serialized).expect("deserialize");
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn invalid_odd_resolution_rejected() {
        let cfg = AppConfig {
            width: 1921,
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn oversized_resolution_and_signed_bitrate_rejected() {
        let big = AppConfig {
            width: 32768,
            height: 32768,
            ..Default::default()
        };
        assert!(big.validate().is_err());

        let high_bitrate = AppConfig {
            bitrate: (i32::MAX as u32) + 1,
            ..Default::default()
        };
        assert!(high_bitrate.validate().is_err());
    }
}
