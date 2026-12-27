//! Pure-Win32 Tray Daemon: zero eframe/egui/winit/OpenGL/font footprint in background.

use std::{
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    ptr::null,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use cambridge_app::{BridgeEngine, diagnostics::run_diagnostics_cancellable, ipc::IpcServer};
use cambridge_core::{IpcCommand, IpcResponse, PipelineState};
use crossbeam_channel::{bounded, select, tick};
use tray_icon::{
    MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, GetCurrentThreadId, OpenEventW, SetEvent,
    },
    UI::WindowsAndMessaging::{
        DispatchMessageW, FindWindowW, GetMessageW, GetWindowThreadProcessId, MSG, PM_NOREMOVE,
        PeekMessageW, PostThreadMessageW, SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
        TranslateMessage, WM_QUIT,
    },
};

pub const TITLE: &str = "CamBridge — 手机虚拟摄像头";
pub const OPEN_SETTINGS_EVENT: &str = r"Local\CamBridge-OpenSettings-v1";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const USB_POLL_INTERVAL: Duration = Duration::from_secs(5);
const CHILD_WATCH_INTERVAL: Duration = Duration::from_millis(500);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Wake an existing `--ui-window` process window owned by `target_pid`.
fn wake_ui_window(target_pid: u32) {
    let title = wide(TITLE);
    let mut pid = 0u32;
    // SAFETY: `title` is NUL-terminated and `pid` is writable.
    unsafe {
        let hwnd = FindWindowW(null(), title.as_ptr());
        if !hwnd.is_null() && GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid == target_pid {
            ShowWindowAsync(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

/// Signal the running UI child (if listening) to switch straight to the Settings tab.
fn signal_open_settings_event() {
    let name = wide(OPEN_SETTINGS_EVENT);
    // SAFETY: Opening and signaling a named auto-reset event with NUL-terminated name.
    unsafe {
        let handle: HANDLE = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !handle.is_null() {
            SetEvent(handle);
            windows_sys::Win32::Foundation::CloseHandle(handle);
        }
    }
}

fn ensure_open_settings_event() -> Option<HANDLE> {
    let name = wide(OPEN_SETTINGS_EVENT);
    // SAFETY: Create a non-inherited auto-reset event for waking the Settings tab.
    let handle = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
    (!handle.is_null()).then_some(handle)
}

fn create_tray() -> Result<TrayIcon> {
    let menu = Menu::new();
    for (id, label) in [
        ("show", "打开主窗口"),
        ("start", "启动摄像头"),
        ("stop", "停止摄像头"),
        ("reconnect", "重新连接"),
        ("settings", "设置"),
        ("quit", "退出"),
    ] {
        if matches!(id, "settings" | "quit") {
            menu.append(&PredefinedMenuItem::separator())?;
        }
        menu.append(&MenuItem::with_id(id, label, true, None))?;
    }
    Ok(TrayIconBuilder::new()
        .with_icon(crate::icon::tray()?)
        .with_tooltip(TITLE)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?)
}

fn menu_command(id: &str) -> Option<IpcCommand> {
    Some(match id {
        "show" => IpcCommand::ShowWindow,
        "settings" => IpcCommand::OpenSettings,
        "start" => IpcCommand::Start,
        "stop" => IpcCommand::Stop,
        "reconnect" => IpcCommand::Reconnect,
        "quit" => IpcCommand::Quit,
        _ => return None,
    })
}

struct UiChild {
    child: Option<Child>,
}

impl UiChild {
    fn new() -> Self {
        Self { child: None }
    }

    fn reap(&mut self, engine: &BridgeEngine) {
        if let Some(child) = self.child.as_mut()
            && matches!(child.try_wait(), Ok(Some(_)) | Err(_))
        {
            self.child = None;
            engine.set_preview_active(false);
        }
    }

    fn open(&mut self, engine: &BridgeEngine, open_settings: bool) {
        self.reap(engine);
        if let Some(child) = self.child.as_ref() {
            let pid = child.id();
            if open_settings {
                signal_open_settings_event();
            }
            wake_ui_window(pid);
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                engine.logs().error(format!("无法获取程序路径：{e}"));
                return;
            }
        };
        let mut cmd = Command::new(exe);
        cmd.arg("--ui-window");
        if open_settings {
            cmd.arg("--open-settings");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        match cmd.spawn() {
            Ok(child) => {
                self.child = Some(child);
            }
            Err(e) => {
                engine.logs().error(format!("无法启动界面进程：{e}"));
            }
        }
    }

    fn terminate(&mut self) {
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + Duration::from_millis(250);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                    return;
                }
                thread::sleep(Duration::from_millis(15));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for UiChild {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn should_poll_usb(state: &PipelineState, wanted: bool, auto_reconnect: bool) -> bool {
    wanted && auto_reconnect && matches!(state, PipelineState::Stopped)
}

/// Runs the persistent pure-Win32 tray daemon until `Quit` posts `WM_QUIT`.
pub fn run_daemon(engine: Arc<BridgeEngine>, start: bool, show_ui: bool) -> Result<()> {
    // Ensure a Win32 message queue exists on this thread before any worker can PostThreadMessageW.
    // SAFETY: MSG is a plain Win32 C struct; all-zero is a valid initial value.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: Valid stack MSG pointer, PM_NOREMOVE leaves queue empty.
    unsafe {
        let _ = PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
    let main_tid = unsafe { GetCurrentThreadId() };
    let settings_event = ensure_open_settings_event();
    let tray = create_tray()?;

    let (commands, rx) = bounded(32);
    let (refresh, requests) = bounded(1);
    let quitting = Arc::new(AtomicBool::new(false));
    let wanted = Arc::new(AtomicBool::new(start));

    let ipc_engine = engine.clone();
    let ipc_commands = commands.clone();
    let ipc_refresh = refresh.clone();
    let ipc_quitting = quitting.clone();
    let server = IpcServer::start(move |cmd| match cmd {
        IpcCommand::Status => {
            let status = ipc_engine.status();
            IpcResponse::with_status(status.state.zh_label(), status)
        }
        IpcCommand::GetLogs => {
            let mut resp = IpcResponse::ok("已获取日志");
            resp.logs = Some(ipc_engine.logs().snapshot());
            resp
        }
        IpcCommand::ClearLogs => {
            ipc_engine.logs().clear();
            IpcResponse::ok("日志已清空")
        }
        IpcCommand::UpdateTransform { transform } => {
            ipc_engine.update_transform(transform);
            IpcResponse::ok("画面变换已更新")
        }
        IpcCommand::SetPreview { enabled } => {
            ipc_engine.set_preview_active(enabled);
            IpcResponse::ok(if enabled {
                "已启用预览"
            } else {
                "已暂停预览"
            })
        }
        IpcCommand::ApplyConfig { config, reconnect } => {
            if let Err(e) = ipc_engine.set_config(*config) {
                return IpcResponse::err(e.to_string());
            }
            if reconnect && ipc_commands.try_send(IpcCommand::Reconnect).is_err() {
                return IpcResponse::err("控制队列已满，请稍后重试");
            }
            let _ = ipc_refresh.try_send(());
            IpcResponse::with_status("配置已应用", ipc_engine.status())
        }
        IpcCommand::ListDevices => match ipc_engine.list_devices_cancellable(Some(&ipc_quitting)) {
            Ok(devices) => {
                let mut resp = IpcResponse::ok(format!("已发现 {} 台设备", devices.len()));
                resp.devices = Some(devices);
                resp
            }
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcCommand::ListCameras { serial } => {
            match ipc_engine.list_cameras_cancellable(serial.as_deref(), Some(&ipc_quitting)) {
                Ok(cameras) => {
                    let mut resp = IpcResponse::ok(format!("已发现 {} 个摄像头", cameras.len()));
                    resp.cameras = Some(cameras);
                    resp
                }
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcCommand::RunDiagnostics => {
            let report = run_diagnostics_cancellable(&ipc_engine.config(), Some(&ipc_quitting));
            let mut resp = IpcResponse::ok("诊断完成");
            resp.diagnostics = Some(report);
            resp
        }
        other => {
            if ipc_commands.try_send(other).is_ok() {
                IpcResponse::ok("已提交控制命令")
            } else {
                IpcResponse::err("控制队列已满，请稍后重试")
            }
        }
    })?;

    // Smart low-overhead USB hotplug watcher: never spawns adb while Running.
    let (usb_tx, usb_rx) = bounded(1);
    let usb_engine = engine.clone();
    let usb_done = quitting.clone();
    let usb_wanted = wanted.clone();
    let usb_worker = thread::Builder::new()
        .name("cambridge-usb".into())
        .spawn(move || {
            let mut online: Vec<String> = Vec::new();
            while !usb_done.load(Acquire) {
                let cfg = usb_engine.config();
                if should_poll_usb(
                    &usb_engine.state(),
                    usb_wanted.load(Acquire),
                    cfg.auto_reconnect,
                ) {
                    if let Ok(list) = usb_engine.list_devices_cancellable(Some(&usb_done)) {
                        let next: Vec<String> = list
                            .into_iter()
                            .filter(|d| d.state.is_ready())
                            .map(|d| d.serial)
                            .collect();
                        let arrived = next.iter().any(|id| {
                            !online.contains(id)
                                && cfg.device_serial.as_ref().is_none_or(|s| s == id)
                        });
                        online = next;
                        if arrived && !usb_done.load(Acquire) {
                            let _ = usb_tx.try_send(());
                        }
                    }
                } else {
                    online.clear();
                }
                let _ = requests.recv_timeout(USB_POLL_INTERVAL);
            }
        })?;

    if start {
        let _ = commands.try_send(IpcCommand::Start);
    }
    if show_ui {
        let _ = commands.try_send(IpcCommand::ShowWindow);
    }

    let ctrl_engine = engine.clone();
    let ctrl_quitting = quitting.clone();
    let ctrl_wanted = wanted.clone();
    let ctrl_refresh = refresh.clone();
    let ctrl_worker = thread::Builder::new()
        .name("cambridge-controls".into())
        .spawn(move || {
            let mut ui = UiChild::new();
            let watch = tick(CHILD_WATCH_INTERVAL);
            while !ctrl_quitting.load(Acquire) {
                let cmd = select! {
                    recv(rx) -> msg => match msg {
                        Ok(cmd) => cmd,
                        Err(_) => break,
                    },
                    recv(MenuEvent::receiver()) -> event => {
                        match event.ok().and_then(|e| menu_command(&e.id.0)) {
                            Some(cmd) => cmd,
                            None => continue,
                        }
                    }
                    recv(TrayIconEvent::receiver()) -> event => match event {
                        Ok(TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }) => {
                            IpcCommand::ShowWindow
                        }
                        _ => continue,
                    },
                    recv(usb_rx) -> _ => {
                        if ctrl_wanted.load(Acquire)
                            && ctrl_engine.config().auto_reconnect
                            && matches!(ctrl_engine.state(), PipelineState::Stopped)
                        {
                            IpcCommand::Start
                        } else {
                            continue;
                        }
                    }
                    recv(watch) -> _ => {
                        ui.reap(&ctrl_engine);
                        continue;
                    }
                };
                match cmd {
                    IpcCommand::ShowWindow => ui.open(&ctrl_engine, false),
                    IpcCommand::OpenSettings => ui.open(&ctrl_engine, true),
                    IpcCommand::Start | IpcCommand::Reconnect => {
                        ctrl_wanted.store(true, Release);
                        let res = if cmd == IpcCommand::Start {
                            ctrl_engine.start()
                        } else {
                            ctrl_engine.reconnect()
                        };
                        if let Err(e) = res {
                            ctrl_engine.logs().error(e.to_string());
                        }
                    }
                    IpcCommand::Stop => {
                        ctrl_wanted.store(false, Release);
                        ctrl_engine.stop();
                    }
                    IpcCommand::Quit => {
                        ctrl_quitting.store(true, Release);
                        ctrl_engine.request_stop();
                        ctrl_engine.set_preview_active(false);
                        ui.terminate();
                        // SAFETY: main_tid belongs to this process's live Win32 message loop.
                        unsafe {
                            PostThreadMessageW(main_tid, WM_QUIT, 0, 0);
                        }
                        break;
                    }
                    _ => {}
                }
            }
            ctrl_quitting.store(true, Release);
            let _ = ctrl_refresh.try_send(());
            ui.terminate();
        })?;

    // Pure Win32 message loop on main thread drives tray-icon events with zero GUI/GPU overhead.
    loop {
        // SAFETY: Valid stack MSG pointer, hWnd=null receives messages for this thread.
        let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if ret <= 0 {
            break;
        }
        // SAFETY: Dispatches the message returned by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    quitting.store(true, Release);
    engine.request_stop();
    engine.set_preview_active(false);
    let _ = refresh.try_send(());
    let _ = commands.try_send(IpcCommand::Quit);
    let mut server = server;
    server.stop();
    let _ = ctrl_worker.join();
    let _ = usb_worker.join();
    engine.stop();
    drop(tray);
    if let Some(handle) = settings_event {
        // SAFETY: Closing the event handle created at startup.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(handle);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cambridge_core::Resolution;

    #[test]
    fn usb_polling_skipped_while_running_or_stopped_without_intent() {
        let running = PipelineState::Running {
            device_label: "test".into(),
            camera_id: "0".into(),
            resolution: Resolution::new(1920, 1080),
        };
        assert!(!should_poll_usb(&running, true, true));
        assert!(!should_poll_usb(&PipelineState::Starting, true, true));
        assert!(!should_poll_usb(&PipelineState::Stopped, false, true));
        assert!(!should_poll_usb(&PipelineState::Stopped, true, false));
        assert!(should_poll_usb(&PipelineState::Stopped, true, true));
    }

    #[test]
    fn menu_ids_map_to_expected_commands() {
        assert_eq!(menu_command("show"), Some(IpcCommand::ShowWindow));
        assert_eq!(menu_command("settings"), Some(IpcCommand::OpenSettings));
        assert_eq!(menu_command("start"), Some(IpcCommand::Start));
        assert_eq!(menu_command("stop"), Some(IpcCommand::Stop));
        assert_eq!(menu_command("reconnect"), Some(IpcCommand::Reconnect));
        assert_eq!(menu_command("quit"), Some(IpcCommand::Quit));
        assert_eq!(menu_command("unknown"), None);
    }
}
