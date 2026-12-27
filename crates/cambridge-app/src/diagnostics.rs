use std::fmt::Write;
use std::sync::atomic::AtomicBool;

use cambridge_core::{
    AndroidDevice, AppConfig, DecoderBackend, DeviceState, DiagnosticCheck, DiagnosticSeverity,
    DiagnosticsReport, Result,
};
use cambridge_scrcpy::{
    AdbClient, ToolPaths, find_adb, find_ffmpeg, find_scrcpy_server,
    server::list_cameras_cancellable, tools::detect_version_cancellable,
};
use cambridge_vcam::{is_obs_virtual_camera_installed, is_virtual_camera_busy};

use DiagnosticSeverity::{Error, Ok as Pass, Warning};

/// Camera enumeration only runs ADB and the server, even if FFmpeg is missing.
pub(crate) fn camera_tools(cfg: &AppConfig, cancel: Option<&AtomicBool>) -> Result<ToolPaths> {
    let adb = find_adb(cfg)?;
    let scrcpy_server = find_scrcpy_server(cfg)?;
    Ok(ToolPaths {
        adb,
        scrcpy_version: detect_version_cancellable(&scrcpy_server, cancel),
        scrcpy_server,
        ffmpeg: Default::default(),
    })
}

pub fn device_summary(device: &AndroidDevice) -> String {
    let state = match device.state {
        DeviceState::Device => "在线",
        DeviceState::Unauthorized => "未授权，请在手机上允许 USB 调试",
        DeviceState::Offline => "离线，请重新连接 USB",
        DeviceState::Other => "不可用",
    };
    format!("{} · {state}", device.display_label())
}

pub fn run_diagnostics(cfg: &AppConfig) -> DiagnosticsReport {
    run_diagnostics_cancellable(cfg, None)
}

pub fn decoder_check(cfg: &AppConfig) -> DiagnosticCheck {
    let detail = match cfg.decoder_backend {
        DecoderBackend::Auto => {
            "自动（优先 Windows 原生 Media Foundation · CMSH264DecoderMFT）".into()
        }
        DecoderBackend::MediaFoundation => {
            "Windows 原生 Media Foundation（CMSH264DecoderMFT，无需 FFmpeg）".into()
        }
        DecoderBackend::Ffmpeg => {
            if cfg.hardware_decode {
                "FFmpeg 管道（已启用 D3D11VA 硬解）".into()
            } else {
                "FFmpeg 管道（CPU 软件解码）".into()
            }
        }
    };
    DiagnosticCheck {
        name: "解码引擎".into(),
        severity: Pass,
        detail,
    }
}

pub fn ffmpeg_missing_severity(backend: DecoderBackend) -> DiagnosticSeverity {
    if backend == DecoderBackend::Ffmpeg {
        Error
    } else {
        Warning
    }
}

pub fn run_diagnostics_cancellable(
    cfg: &AppConfig,
    cancel: Option<&AtomicBool>,
) -> DiagnosticsReport {
    let mut report = DiagnosticsReport::default();
    let mut add = |name: &str, severity, detail: String| {
        report.checks.push(DiagnosticCheck {
            name: name.into(),
            severity,
            detail,
        });
    };

    match cfg.validate() {
        Ok(()) => add(
            "配置",
            Pass,
            format!("{}x{}，{} fps", cfg.width, cfg.height, cfg.fps),
        ),
        Err(e) => add("配置", Error, e.to_string()),
    }
    let decoder = decoder_check(cfg);
    add(&decoder.name, decoder.severity, decoder.detail);
    if is_obs_virtual_camera_installed() {
        add("OBS 虚拟摄像头", Pass, "已注册".into());
    } else {
        add(
            "OBS 虚拟摄像头",
            Error,
            "未注册，请检查 OBS Studio 安装".into(),
        );
    }
    if is_virtual_camera_busy() {
        add(
            "共享内存",
            Warning,
            "虚拟摄像头正被占用（可能是当前实例）".into(),
        );
    } else {
        add("共享内存", Pass, "空闲".into());
    }

    let adb = find_adb(cfg);
    let server = find_scrcpy_server(cfg);
    let ffmpeg = find_ffmpeg(cfg);
    let version = server
        .as_ref()
        .map(|path| detect_version_cancellable(path, cancel))
        .ok();
    for (name, result) in [("ADB", &adb), ("scrcpy-server", &server)] {
        match result {
            Ok(path) => {
                let mut detail = path.display().to_string();
                if name == "scrcpy-server"
                    && let Some(version) = &version
                {
                    let _ = write!(detail, "（版本 {version}）");
                }
                add(name, Pass, detail);
            }
            Err(e) => add(name, Error, format!("未找到工具，{e}")),
        }
    }
    match &ffmpeg {
        Ok(path) => {
            let mut detail = path.display().to_string();
            if cfg.decoder_backend != DecoderBackend::Ffmpeg {
                detail.push_str("（可选备用回退）");
            }
            add("FFmpeg", Pass, detail);
        }
        Err(e) => {
            let severity = ffmpeg_missing_severity(cfg.decoder_backend);
            let detail = if severity == Warning {
                format!("未找到（可选回退；默认使用 Windows 原生 Media Foundation），{e}")
            } else {
                format!("未找到工具，{e}")
            };
            add("FFmpeg", severity, detail);
        }
    }

    if let Ok(path) = adb {
        let client = AdbClient::new(&path);
        match client.list_devices_cancellable(cancel) {
            Err(e) => add("安卓设备", Error, format!("枚举失败，{e}")),
            Ok(devices) => {
                for device in &devices {
                    add(
                        "安卓设备",
                        if device.state.is_ready() {
                            Pass
                        } else {
                            Warning
                        },
                        device_summary(device),
                    );
                }
                if let Some(device) = devices.iter().find(|d| d.state.is_ready()) {
                    if let (Ok(scrcpy_server), Some(scrcpy_version)) = (server, version) {
                        let tools = ToolPaths {
                            adb: path,
                            scrcpy_server,
                            scrcpy_version,
                            ffmpeg: ffmpeg.unwrap_or_default(),
                        };
                        match list_cameras_cancellable(&client, &tools, &device.serial, cancel) {
                            Ok(cameras) if cameras.is_empty() => {
                                add("摄像头", Error, "未找到可用摄像头".into())
                            }
                            Ok(cameras) => add(
                                "摄像头",
                                Pass,
                                cameras
                                    .iter()
                                    .map(|cam| cam.display_label())
                                    .collect::<Vec<_>>()
                                    .join("、"),
                            ),
                            Err(e) => add("摄像头", Error, format!("枚举失败，{e}")),
                        }
                    }
                } else {
                    add(
                        "安卓设备",
                        Error,
                        "没有在线设备，请连接手机并开启 USB 调试".into(),
                    );
                }
            }
        }
    }
    report
}

pub fn format_diagnostics_report(report: &DiagnosticsReport) -> String {
    let mut text = String::from("CamBridge 诊断报告");
    for check in &report.checks {
        let tag = match check.severity {
            Pass => "正常",
            Warning => "注意",
            Error => "错误",
        };
        let _ = write!(text, "\n[{tag}] {}　{}", check.name, check.detail);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_device_states_and_severity_in_chinese() {
        let devices = cambridge_scrcpy::adb::parse_devices("A unauthorized\nB offline\nC device");
        let report = DiagnosticsReport {
            checks: devices
                .iter()
                .map(|device| DiagnosticCheck {
                    name: "设备".into(),
                    detail: device_summary(device),
                    severity: if device.state.is_ready() {
                        Pass
                    } else {
                        Warning
                    },
                })
                .collect(),
        };
        let text = format_diagnostics_report(&report);
        assert!(text.contains("[注意] 设备　A · 未授权"));
        assert!(text.contains("[注意] 设备　B · 离线"));
        assert!(text.contains("[正常] 设备　C · 在线"));
    }

    #[test]
    fn decoder_check_and_missing_ffmpeg_severity() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.decoder_backend, DecoderBackend::Auto);
        let auto = decoder_check(&cfg);
        assert_eq!(auto.name, "解码引擎");
        assert_eq!(auto.severity, Pass);
        assert!(auto.detail.contains("Media Foundation"));
        assert_eq!(ffmpeg_missing_severity(cfg.decoder_backend), Warning);

        cfg.decoder_backend = DecoderBackend::MediaFoundation;
        assert_eq!(decoder_check(&cfg).severity, Pass);
        assert_eq!(ffmpeg_missing_severity(cfg.decoder_backend), Warning);

        cfg.decoder_backend = DecoderBackend::Ffmpeg;
        cfg.hardware_decode = true;
        let ff = decoder_check(&cfg);
        assert_eq!(ff.severity, Pass);
        assert!(ff.detail.contains("D3D11VA"));
        assert_eq!(ffmpeg_missing_severity(cfg.decoder_backend), Error);
    }
}
