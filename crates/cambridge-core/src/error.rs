use thiserror::Error;

#[derive(Debug, Error)]
pub enum CamBridgeError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("external tool not found: {tool} ({hint})")]
    ToolNotFound { tool: String, hint: String },

    #[error("ADB error: {0}")]
    Adb(String),

    #[error("device not found or offline: {0}")]
    DeviceUnavailable(String),

    #[error("device unauthorized: please confirm USB debugging prompt on phone ({0})")]
    DeviceUnauthorized(String),

    #[error("camera unavailable or busy: {0}")]
    CameraBusy(String),

    #[error("scrcpy protocol error: {0}")]
    Protocol(String),

    #[error("video decoder error: {0}")]
    Decoder(String),

    #[error("OBS Virtual Camera not installed or not registered ({0})")]
    VirtualCameraNotInstalled(String),

    #[error("OBS Virtual Camera is already in use by another producer (e.g. OBS Studio)")]
    VirtualCameraConflict,

    #[error("virtual camera error: {0}")]
    VirtualCamera(String),

    #[error("IPC error: {0}")]
    Ipc(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, CamBridgeError>;
