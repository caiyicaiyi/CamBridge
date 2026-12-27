use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    Device,
    Unauthorized,
    Offline,
    Other,
}

impl DeviceState {
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Device)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidDevice {
    pub serial: String,
    pub state: DeviceState,
    pub model: Option<String>,
    pub product: Option<String>,
    pub transport_id: Option<String>,
}

impl AndroidDevice {
    pub fn display_label(&self) -> String {
        match &self.model {
            Some(model) if !model.is_empty() => format!("{model} ({})", self.serial),
            _ => self.serial.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraFacing {
    Back,
    Front,
    External,
    Unknown,
}

impl fmt::Display for CameraFacing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Back => write!(f, "后置"),
            Self::Front => write!(f, "前置"),
            Self::External => write!(f, "外置"),
            Self::Unknown => write!(f, "未知"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraSize {
    pub width: u32,
    pub height: u32,
}

impl fmt::Display for CameraSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraInfo {
    pub id: String,
    pub facing: CameraFacing,
    pub active_array_size: Option<CameraSize>,
    pub supported_fps: Vec<u32>,
    pub supported_sizes: Vec<CameraSize>,
    pub zoom_range: Option<String>,
}

impl CameraInfo {
    pub fn display_label(&self) -> String {
        let size_part = self
            .active_array_size
            .map(|s| format!(", {s}"))
            .unwrap_or_default();
        format!("摄像头 {} ({}{})", self.id, self.facing, size_part)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

impl AudioOutputDevice {
    pub fn display_label(&self) -> String {
        if self.is_default {
            format!("{}（默认）", self.name)
        } else {
            self.name.clone()
        }
    }
}
