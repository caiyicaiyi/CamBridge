mod icon;
mod tray;
mod ui;

use std::{
    io,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use cambridge_app::{
    BridgeEngine,
    cli::CliArgs,
    diagnostics::{device_summary, format_diagnostics_report, run_diagnostics},
    ipc::{INSTANCE_NAME, IpcServer, SingleInstanceGuard, send_ipc_command},
    release_private_console,
};
use cambridge_core::{
    AppConfig, DiagnosticCheck, DiagnosticSeverity, IpcCommand, IpcResponse, PipelineState,
};
use clap::Parser;
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_console_event(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        INTERRUPTED.store(true, Ordering::Release);
        return 1;
    }
    0
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(io::stderr)
        .init();
    match run(CliArgs::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("CamBridge 错误：{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn remote(cmd: IpcCommand) -> Result<()> {
    let reply = send_ipc_command(&cmd, Duration::from_secs(1))?;
    if !reply.ok {
        bail!("{}", reply.message);
    }
    println!("{}", reply.message);
    if let Some(status) = reply.status {
        println!("{}", serde_json::to_string_pretty(&status)?);
    }
    Ok(())
}

fn run(args: CliArgs) -> Result<()> {
    if let Some(cmd) = args.remote_command() {
        return remote(cmd);
    }
    let is_utility_cli = args.diagnose
        || args.list_devices
        || args.list_cameras
        || args.list_audio_devices
        || args.wireless_connect.is_some()
        || args.wireless_enable;
    let _guard = if is_utility_cli {
        None
    } else {
        let Some(guard) = SingleInstanceGuard::acquire(INSTANCE_NAME)? else {
            if args.start && args.has_capture_overrides() {
                bail!(
                    "CamBridge 已在运行，远程 --start 不支持覆盖设备/摄像头/分辨率参数；请在主界面修改设置，或先运行 cambridge --quit 后再带参数启动"
                );
            }
            if args.headless_run.is_some() {
                bail!("CamBridge 已在运行，请先退出已有实例");
            }
            return remote(if args.start {
                IpcCommand::Start
            } else {
                IpcCommand::ShowWindow
            });
        };
        Some(guard)
    };
    let loaded = AppConfig::load_from_path(&AppConfig::default_config_path());
    let (mut cfg, load_error) = match loaded {
        Ok(cfg) => (cfg, None),
        Err(e) if args.diagnose => (AppConfig::default(), Some(e)),
        Err(e) => return Err(e.into()),
    };
    args.apply_overrides(&mut cfg);
    if args.diagnose {
        let mut report = run_diagnostics(&cfg);
        if let Some(error) = load_error {
            report.checks.insert(
                0,
                DiagnosticCheck {
                    name: "配置文件".into(),
                    severity: DiagnosticSeverity::Error,
                    detail: format!("无法加载配置，其他检查使用默认值。{error}"),
                },
            );
        }
        println!("{}", format_diagnostics_report(&report));
        if report.has_errors() {
            bail!("诊断发现错误，请检查以上项目");
        }
        return Ok(());
    }
    if let Some(target) = args.wireless_connect.as_deref() {
        let engine = BridgeEngine::new(cfg);
        let addr = engine.connect_wireless(target)?;
        println!("已连接无线 ADB：{addr}");
        return Ok(());
    }
    if args.wireless_enable {
        let engine = BridgeEngine::new(cfg);
        let addr = engine.enable_wireless_from_usb(args.serial.as_deref(), 5555)?;
        println!("{addr}");
        return Ok(());
    }
    if args.list_audio_devices {
        let engine = BridgeEngine::new(cfg);
        let devices = engine.list_audio_outputs()?;
        if devices.is_empty() {
            println!("未发现可用的音频输出设备");
        }
        for device in devices {
            println!("{}  [{}]", device.display_label(), device.id);
        }
        return Ok(());
    }
    if args.list_devices || args.list_cameras {
        let engine = BridgeEngine::new(cfg);
        if args.list_devices {
            let devices = engine.list_devices()?;
            if devices.is_empty() {
                println!("未发现安卓设备");
            }
            for device in devices {
                println!("{}", device_summary(&device));
            }
        } else {
            let cameras = engine.list_cameras(args.serial.as_deref())?;
            if cameras.is_empty() {
                println!("未发现摄像头");
            }
            for camera in cameras {
                let sizes = camera
                    .supported_sizes
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                println!(
                    "{} · 帧率 {:?} · {}",
                    camera.display_label(),
                    camera.supported_fps,
                    sizes.join(" ")
                );
            }
        }
        return Ok(());
    }
    cfg.validate()?;
    let auto_start = args.start || cfg.auto_start_on_launch;
    let engine = Arc::new(BridgeEngine::new(cfg));
    if let Some(seconds) = args.headless_run {
        run_console(engine, true, Some(seconds))
    } else {
        release_private_console();
        ui::run_app(engine, auto_start, !args.tray)
    }
}

fn run_console(engine: Arc<BridgeEngine>, start: bool, headless: Option<u64>) -> Result<()> {
    // SAFETY: The handler only touches a static atomic and lives for the entire process.
    if unsafe { SetConsoleCtrlHandler(Some(on_console_event), 1) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let (tx, rx) = crossbeam_channel::bounded(16);
    let control = engine.clone();
    let mut server = IpcServer::start(move |cmd| match cmd {
        IpcCommand::Status => {
            let status = control.status();
            IpcResponse::with_status(status.state.zh_label(), status)
        }
        IpcCommand::ShowWindow | IpcCommand::OpenSettings => {
            IpcResponse::err("当前实例在控制台模式运行，没有图形界面")
        }
        _ if tx.try_send(cmd.clone()).is_ok() => IpcResponse::ok("已提交控制命令"),
        _ => IpcResponse::err("控制队列已满，请稍后重试"),
    })?;
    if start {
        engine.start()?;
    }
    let began = Instant::now();
    let mut last_print = 0;
    let mut previous = PipelineState::Stopped;
    let mut fatal = None;
    let mut wrote_frames = false;
    while !INTERRUPTED.load(Ordering::Acquire) {
        let elapsed = began.elapsed().as_secs();
        let state = engine.state();
        if headless.is_some() && elapsed > last_print {
            let stats = engine.stats();
            println!(
                "t={elapsed} in_fps={:.2} out_fps={:.2} written={} dropped={} state={}",
                stats.input_fps,
                stats.output_fps,
                stats.frames_written,
                stats.frames_dropped,
                state.zh_label()
            );
            last_print = elapsed;
        }
        if headless.is_none() && state != previous {
            println!("{}", state.zh_label());
            previous = state.clone();
        }
        if let Some(seconds) = headless {
            if let PipelineState::Error { message } = state {
                fatal = Some(message);
                break;
            }
            if seconds > 0 && elapsed >= seconds {
                break;
            }
        }
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(IpcCommand::Start) => {
                wrote_frames |= engine.stats().frames_written > 0;
                engine.start()?;
            }
            Ok(IpcCommand::Reconnect) => {
                wrote_frames |= engine.stats().frames_written > 0;
                engine.reconnect()?;
            }
            Ok(IpcCommand::Stop) => engine.stop(),
            Ok(IpcCommand::Quit) => break,
            _ => {}
        }
    }
    engine.request_stop();
    server.stop();
    engine.stop();
    if let Some(message) = fatal {
        bail!("{message}");
    }
    if headless.is_some() && !wrote_frames && engine.stats().frames_written == 0 {
        bail!("运行期间没有向虚拟摄像头写入视频帧");
    }
    Ok(())
}
