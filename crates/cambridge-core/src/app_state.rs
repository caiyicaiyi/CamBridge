use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{AppConfig, TransformConfig};
use crate::device::{AndroidDevice, CameraInfo};
use crate::frame::Resolution;
use crate::stats::{DiagnosticsReport, PipelineStatsSnapshot};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PipelineState {
    #[default]
    Stopped,
    Starting,
    Running {
        device_label: String,
        camera_id: String,
        resolution: Resolution,
    },
    Reconnecting {
        attempt: u32,
        reason: String,
    },
    Error {
        message: String,
    },
}

impl PipelineState {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Running { .. } | Self::Reconnecting { .. }
        )
    }

    pub fn zh_label(&self) -> String {
        match self {
            Self::Stopped => "已停止".to_string(),
            Self::Starting => "正在启动...".to_string(),
            Self::Running {
                device_label,
                camera_id,
                resolution,
            } => format!(
                "运行中 · {} · 摄像头 {} ({}x{})",
                device_label, camera_id, resolution.width, resolution.height
            ),
            Self::Reconnecting { attempt, reason } => {
                format!("正在重连 (第 {attempt} 次): {reason}")
            }
            Self::Error { message } => format!("错误: {message}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcCommand {
    Start,
    Stop,
    Reconnect,
    ShowWindow,
    OpenSettings,
    Quit,
    Status,
    ListDevices,
    ListCameras {
        #[serde(default)]
        serial: Option<String>,
    },
    RunDiagnostics,
    GetLogs,
    ClearLogs,
    ApplyConfig {
        config: Box<AppConfig>,
        #[serde(default)]
        reconnect: bool,
    },
    UpdateTransform {
        transform: TransformConfig,
    },
    SetPreview {
        enabled: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AppStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<AndroidDevice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cameras: Option<Vec<CameraInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<DiagnosticsReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs: Option<Vec<LogEntry>>,
}

impl IpcResponse {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            status: None,
            devices: None,
            cameras: None,
            diagnostics: None,
            logs: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            status: None,
            devices: None,
            cameras: None,
            diagnostics: None,
            logs: None,
        }
    }

    pub fn with_status(message: impl Into<String>, status: AppStatus) -> Self {
        Self {
            ok: true,
            message: message.into(),
            status: Some(status),
            devices: None,
            cameras: None,
            diagnostics: None,
            logs: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStatus {
    pub state: PipelineState,
    pub stats: PipelineStatsSnapshot,
    pub config: AppConfig,
    pub vcam_installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_decoder: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp_ms: u64,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct LogBuffer {
    capacity: usize,
    entries: Arc<Mutex<VecDeque<LogEntry>>>,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        Self {
            capacity: cap,
            entries: Arc::new(Mutex::new(VecDeque::with_capacity(cap))),
        }
    }

    pub fn push(&self, level: LogLevel, message: impl Into<String>) {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        while guard.len() >= self.capacity {
            guard.pop_front();
        }
        guard.push_back(LogEntry {
            timestamp_ms,
            level,
            message: message.into(),
        });
    }

    pub fn info(&self, msg: impl Into<String>) {
        self.push(LogLevel::Info, msg);
    }

    pub fn warn(&self, msg: impl Into<String>) {
        self.push(LogLevel::Warn, msg);
    }

    pub fn error(&self, msg: impl Into<String>) {
        self.push(LogLevel::Error, msg);
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_buffer_respects_capacity() {
        let buf = LogBuffer::new(16);
        for i in 0..32 {
            buf.info(format!("line {i}"));
        }
        let items = buf.snapshot();
        assert_eq!(items.len(), 16);
        assert_eq!(items.first().unwrap().message, "line 16");
        assert_eq!(items.last().unwrap().message, "line 31");
    }
}
