//! Headless ADB + scrcpy v5.2 camera capture client and low-latency H.264 -> NV12 decoder.

pub mod adb;
pub mod audio;
pub mod capture;
pub mod decoder;
pub mod mf_decoder;
pub mod protocol;
pub mod server;
pub mod tools;

pub use adb::{AdbClient, AdbTunnel, parse_wifi_ipv4, validate_wireless_target};
pub use audio::{AudioControls, WasapiOutput, apply_gain_s16le, list_audio_output_devices};
pub use capture::{CaptureOptions, ScrcpyCaptureSession};
pub use decoder::FfmpegPipeDecoder;
pub use mf_decoder::MediaFoundationDecoder;
pub use server::{ScrcpyServerProcess, list_cameras};
pub use tools::{ToolPaths, discover_tools, find_adb, find_ffmpeg, find_scrcpy_server};
