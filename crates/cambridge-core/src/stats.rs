use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Default)]
pub struct PipelineStats {
    pub packets_received: AtomicU64,
    pub frames_decoded: AtomicU64,
    pub frames_written: AtomicU64,
    pub frames_dropped: AtomicU64,
    pub reconnect_count: AtomicU64,
    pub input_fps_milli: AtomicU64,
    pub output_fps_milli: AtomicU64,
    pub current_width: AtomicU64,
    pub current_height: AtomicU64,
    pub last_latency_us: AtomicU64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineStatsSnapshot {
    pub packets_received: u64,
    pub frames_decoded: u64,
    pub frames_written: u64,
    pub frames_dropped: u64,
    pub reconnect_count: u64,
    pub input_fps: f64,
    pub output_fps: f64,
    pub current_width: u32,
    pub current_height: u32,
    pub last_latency_ms: f64,
}

impl PipelineStats {
    pub fn snapshot(&self) -> PipelineStatsSnapshot {
        PipelineStatsSnapshot {
            packets_received: self.packets_received.load(Ordering::Relaxed),
            frames_decoded: self.frames_decoded.load(Ordering::Relaxed),
            frames_written: self.frames_written.load(Ordering::Relaxed),
            frames_dropped: self.frames_dropped.load(Ordering::Relaxed),
            reconnect_count: self.reconnect_count.load(Ordering::Relaxed),
            input_fps: self.input_fps_milli.load(Ordering::Relaxed) as f64 / 1000.0,
            output_fps: self.output_fps_milli.load(Ordering::Relaxed) as f64 / 1000.0,
            current_width: self.current_width.load(Ordering::Relaxed) as u32,
            current_height: self.current_height.load(Ordering::Relaxed) as u32,
            last_latency_ms: self.last_latency_us.load(Ordering::Relaxed) as f64 / 1000.0,
        }
    }

    pub fn reset(&self) {
        self.packets_received.store(0, Ordering::Relaxed);
        self.frames_decoded.store(0, Ordering::Relaxed);
        self.frames_written.store(0, Ordering::Relaxed);
        self.frames_dropped.store(0, Ordering::Relaxed);
        self.input_fps_milli.store(0, Ordering::Relaxed);
        self.output_fps_milli.store(0, Ordering::Relaxed);
        self.last_latency_us.store(0, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Ok,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub name: String,
    pub severity: DiagnosticSeverity,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiagnosticsReport {
    pub checks: Vec<DiagnosticCheck>,
}

impl DiagnosticsReport {
    pub fn has_errors(&self) -> bool {
        self.checks
            .iter()
            .any(|c| c.severity == DiagnosticSeverity::Error)
    }
}
