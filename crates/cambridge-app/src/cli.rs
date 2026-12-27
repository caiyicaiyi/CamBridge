use cambridge_core::{AppConfig, IpcCommand, Rotation};
use clap::{ArgGroup, Parser};

#[derive(Debug, Default, Parser)]
#[command(
    name = "cambridge",
    version,
    about = "将安卓手机摄像头接入 OBS 虚拟摄像头"
)]
#[command(group(ArgGroup::new("mode").args(["start", "stop", "status", "quit", "list_devices", "list_cameras", "diagnose", "headless_run"])))]
pub struct CliArgs {
    /// 启动摄像头
    #[arg(long)]
    pub start: bool,
    /// 停止摄像头，保留实例
    #[arg(long)]
    pub stop: bool,
    /// 启动时隐藏主窗口
    #[arg(long)]
    pub tray: bool,
    /// 内部参数：仅启动按需图形界面进程
    #[arg(long, hide = true)]
    pub ui_window: bool,
    /// 内部参数：启动图形界面时直接打开设置页
    #[arg(long, hide = true)]
    pub open_settings: bool,
    /// 列出安卓设备
    #[arg(long)]
    pub list_devices: bool,
    /// 列出摄像头及支持的分辨率
    #[arg(long)]
    pub list_cameras: bool,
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
    #[arg(long)]
    pub mirror: bool,
    #[arg(long, value_parser = parse_rotation, value_name="0|90|180|270")]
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

impl CliArgs {
    pub fn has_capture_overrides(&self) -> bool {
        self.serial.is_some()
            || self.camera_id.is_some()
            || self.width.is_some()
            || self.height.is_some()
            || self.fps.is_some()
            || self.bitrate.is_some()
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
        for (flag, value) in [
            ("--serial", "test"),
            ("--camera-id", "0"),
            ("--width", "1920"),
            ("--height", "1080"),
            ("--fps", "30"),
            ("--bitrate", "16000000"),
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
        assert!(parse("--ui-window").ui_window);
        assert!(parse("--open-settings").open_settings);
        let ui_settings =
            CliArgs::try_parse_from(["cambridge", "--ui-window", "--open-settings"]).unwrap();
        assert!(ui_settings.ui_window);
        assert!(ui_settings.open_settings);
        assert!(parse("--list-devices").list_devices);
        assert!(parse("--list-cameras").list_cameras);
        assert!(parse("--diagnose").diagnose);
        assert_eq!(parse("--stop").remote_command(), Some(IpcCommand::Stop));
        assert_eq!(parse("--status").remote_command(), Some(IpcCommand::Status));
        assert_eq!(parse("--quit").remote_command(), Some(IpcCommand::Quit));
        assert!(CliArgs::try_parse_from(["cambridge", "--start", "--quit"]).is_err());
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
        assert!(cfg.transform.mirror_horizontal);
        assert_eq!(cfg.transform.rotation, Rotation::Deg270);
        assert!(CliArgs::try_parse_from(["cambridge", "--rotate", "45"]).is_err());
    }
}
