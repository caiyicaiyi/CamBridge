use cambridge_core::{AppConfig, DecoderBackend, IpcCommand, Rotation};
use clap::{ArgGroup, Parser};

#[derive(Debug, Default, Parser)]
#[command(
    name = "cambridge",
    version,
    about = "将安卓手机摄像头接入 OBS 虚拟摄像头"
)]
#[command(group(ArgGroup::new("mode").args([
    "start",
    "stop",
    "status",
    "quit",
    "list_devices",
    "list_cameras",
    "list_audio_devices",
    "diagnose",
    "headless_run",
    "wireless_connect",
    "wireless_enable",
])))]
pub struct CliArgs {
    /// 启动摄像头
    #[arg(long)]
    pub start: bool,
    /// 停止摄像头，保留实例
    #[arg(long)]
    pub stop: bool,
    /// 启动时隐藏主窗口到系统托盘
    #[arg(long)]
    pub tray: bool,
    /// 列出安卓设备
    #[arg(long)]
    pub list_devices: bool,
    /// 列出摄像头及支持的分辨率
    #[arg(long)]
    pub list_cameras: bool,
    /// 列出 Windows WASAPI 音频输出设备
    #[arg(long)]
    pub list_audio_devices: bool,
    /// 检查配置、工具、设备和虚拟摄像头
    #[arg(long)]
    pub diagnose: bool,
    /// 查询运行状态
    #[arg(long)]
    pub status: bool,
    /// 退出运行中的实例
    #[arg(long)]
    pub quit: bool,
    /// 无界面运行指定秒数，0 表示运行至 Ctrl+C
    #[arg(long, value_name = "SECONDS")]
    pub headless_run: Option<u64>,
    /// 连接无线 ADB 地址（IP 或 IP:端口）
    #[arg(long, value_name = "IP[:PORT]")]
    pub wireless_connect: Option<String>,
    /// 将当前 USB 设备切换为无线 ADB（端口 5555）并连接
    #[arg(long)]
    pub wireless_enable: bool,
    #[arg(long)]
    pub serial: Option<String>,
    #[arg(long)]
    pub camera_id: Option<String>,
    #[arg(long)]
    pub width: Option<u32>,
    #[arg(long)]
    pub height: Option<u32>,
    #[arg(long)]
    pub fps: Option<u32>,
    #[arg(long)]
    pub bitrate: Option<u32>,
    /// 选择 H.264 解码引擎
    #[arg(long, value_parser = parse_decoder, value_name = "auto|mf|ffmpeg")]
    pub decoder: Option<DecoderBackend>,
    /// 摄像头变焦倍数（例如 0.65、1.0、2.0）
    #[arg(long, value_name = "FACTOR")]
    pub zoom: Option<f32>,
    /// 推流时开启手机补光灯
    #[arg(long)]
    pub torch: bool,
    /// 启用 Camera2 高速模式（60/120fps）
    #[arg(long)]
    pub high_speed: bool,
    /// 转发手机麦克风音频到 Windows 音频输出设备
    #[arg(long)]
    pub audio: bool,
    #[arg(long)]
    pub mirror: bool,
    #[arg(long, value_parser = parse_rotation, value_name = "0|90|180|270")]
    pub rotate: Option<Rotation>,
}

fn parse_rotation(input: &str) -> Result<Rotation, String> {
    match input {
        "0" => Ok(Rotation::Deg0),
        "90" => Ok(Rotation::Deg90),
        "180" => Ok(Rotation::Deg180),
        "270" => Ok(Rotation::Deg270),
        _ => Err("旋转角度必须是 0、90、180 或 270".into()),
    }
}

fn parse_decoder(input: &str) -> Result<DecoderBackend, String> {
    match input.to_ascii_lowercase().as_str() {
        "auto" => Ok(DecoderBackend::Auto),
        "mf" | "media-foundation" | "media_foundation" => Ok(DecoderBackend::MediaFoundation),
        "ffmpeg" => Ok(DecoderBackend::Ffmpeg),
        _ => Err("解码引擎必须是 auto、mf 或 ffmpeg".into()),
    }
}

impl CliArgs {
    pub fn has_capture_overrides(&self) -> bool {
        self.serial.is_some()
            || self.camera_id.is_some()
            || self.width.is_some()
            || self.height.is_some()
            || self.fps.is_some()
            || self.bitrate.is_some()
            || self.decoder.is_some()
            || self.zoom.is_some()
            || self.torch
            || self.high_speed
            || self.audio
            || self.mirror
            || self.rotate.is_some()
    }

    pub fn remote_command(&self) -> Option<IpcCommand> {
        if self.stop {
            Some(IpcCommand::Stop)
        } else if self.status {
            Some(IpcCommand::Status)
        } else if self.quit {
            Some(IpcCommand::Quit)
        } else {
            None
        }
    }

    /// CLI overrides are transient and never saved to the user's config file.
    pub fn apply_overrides(&self, cfg: &mut AppConfig) {
        if let Some(serial) = &self.serial {
            cfg.device_serial = Some(serial.clone());
        }
        if let Some(id) = &self.camera_id {
            cfg.camera_id.clone_from(id);
        }
        cfg.width = self.width.unwrap_or(cfg.width);
        cfg.height = self.height.unwrap_or(cfg.height);
        cfg.fps = self.fps.unwrap_or(cfg.fps);
        cfg.bitrate = self.bitrate.unwrap_or(cfg.bitrate);
        if let Some(decoder) = self.decoder {
            cfg.decoder_backend = decoder;
        }
        if let Some(zoom) = self.zoom {
            cfg.camera_zoom = zoom;
        }
        cfg.camera_torch |= self.torch;
        cfg.camera_high_speed |= self.high_speed;
        cfg.audio |= self.audio;
        cfg.transform.mirror_horizontal |= self.mirror;
        cfg.transform.rotation = self.rotate.unwrap_or(cfg.transform.rotation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_each_explicit_start_override_even_at_default_values() {
        let parse = |args: &[&str]| {
            CliArgs::try_parse_from(
                ["cambridge", "--start"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
            .unwrap()
            .has_capture_overrides()
        };
        assert!(!parse(&[]));
        assert!(!parse(&["--tray"]));
        assert!(parse(&["--mirror"]));
        assert!(parse(&["--torch"]));
        assert!(parse(&["--high-speed"]));
        assert!(parse(&["--audio"]));
        for (flag, value) in [
            ("--serial", "test"),
            ("--camera-id", "0"),
            ("--width", "1920"),
            ("--height", "1080"),
            ("--fps", "30"),
            ("--bitrate", "16000000"),
            ("--decoder", "auto"),
            ("--zoom", "1.0"),
            ("--rotate", "0"),
        ] {
            assert!(parse(&[flag, value]), "{flag}");
        }
    }

    #[test]
    fn parses_all_modes() {
        let parse = |flag: &str| CliArgs::try_parse_from(["cambridge", flag]).unwrap();
        assert!(parse("--start").start);
        assert!(parse("--tray").tray);
        assert!(parse("--list-devices").list_devices);
        assert!(parse("--list-cameras").list_cameras);
        assert!(parse("--list-audio-devices").list_audio_devices);
        assert!(parse("--diagnose").diagnose);
        assert!(parse("--wireless-enable").wireless_enable);
        assert_eq!(
            CliArgs::try_parse_from(["cambridge", "--wireless-connect", "192.168.1.50:5555"])
                .unwrap()
                .wireless_connect
                .as_deref(),
            Some("192.168.1.50:5555")
        );
        assert_eq!(parse("--stop").remote_command(), Some(IpcCommand::Stop));
        assert_eq!(parse("--status").remote_command(), Some(IpcCommand::Status));
        assert_eq!(parse("--quit").remote_command(), Some(IpcCommand::Quit));
        assert!(CliArgs::try_parse_from(["cambridge", "--start", "--quit"]).is_err());
        assert!(CliArgs::try_parse_from(["cambridge", "--list-audio-devices", "--start"]).is_err());
        assert!(CliArgs::try_parse_from(["cambridge", "--wireless-enable", "--start"]).is_err());
        assert!(CliArgs::try_parse_from(["cambridge", "--ui-window"]).is_err());
        assert!(CliArgs::try_parse_from(["cambridge", "--open-settings"]).is_err());
    }

    #[test]
    fn headless_and_overrides() {
        let args = CliArgs::try_parse_from([
            "cambridge",
            "--headless-run",
            "0",
            "--serial",
            "test",
            "--camera-id",
            "test-camera",
            "--width",
            "640",
            "--height",
            "480",
            "--fps",
            "24",
            "--bitrate",
            "1000000",
            "--decoder",
            "mf",
            "--zoom",
            "2.0",
            "--torch",
            "--high-speed",
            "--audio",
            "--mirror",
            "--rotate",
            "270",
        ])
        .unwrap();
        assert_eq!(args.headless_run, Some(0));
        let mut cfg = AppConfig::default();
        args.apply_overrides(&mut cfg);
        assert_eq!(cfg.device_serial.as_deref(), Some("test"));
        assert_eq!(cfg.camera_id, "test-camera");
        assert_eq!(
            (cfg.width, cfg.height, cfg.fps, cfg.bitrate),
            (640, 480, 24, 1_000_000)
        );
        assert_eq!(cfg.decoder_backend, DecoderBackend::MediaFoundation);
        assert!((cfg.camera_zoom - 2.0).abs() < f32::EPSILON);
        assert!(cfg.camera_torch);
        assert!(cfg.camera_high_speed);
        assert!(cfg.audio);
        assert!(cfg.transform.mirror_horizontal);
        assert_eq!(cfg.transform.rotation, Rotation::Deg270);
        assert!(CliArgs::try_parse_from(["cambridge", "--rotate", "45"]).is_err());
        assert!(CliArgs::try_parse_from(["cambridge", "--decoder", "nvdec"]).is_err());
    }
}
