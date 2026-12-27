use std::{
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use cambridge_app::{BridgeEngine, ipc::IpcServer};
use cambridge_core::{AndroidDevice, IpcCommand, IpcResponse};
use crossbeam_channel::{Sender, bounded, select};
use eframe::egui::{Context, ViewportCommand};
use tray_icon::{
    MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

pub const TITLE: &str = "CamBridge — 手机虚拟摄像头";

// A hidden Win32 window may never receive WM_PAINT, so egui's queued viewport
// commands alone cannot wake it. Only restore the window owned by this process.
fn wake_window() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, SW_RESTORE, ShowWindowAsync,
    };
    let title: Vec<u16> = TITLE.encode_utf16().chain([0]).collect();
    let mut pid = 0;
    // SAFETY: title is terminated and the process ID output is writable.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == std::process::id()
        {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
    }
}

fn create() -> anyhow::Result<TrayIcon> {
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

pub enum UiCommand {
    ShowWindow,
    OpenSettings,
    Devices(Result<Vec<AndroidDevice>, String>),
}

// A hidden window may not drain events for days. Coalesce each kind of update
// without ever blocking the control pump or losing a pending settings request.
#[derive(Default)]
struct Pending {
    window: Option<UiCommand>,
    devices: Option<UiCommand>,
}

impl Pending {
    fn push(&mut self, event: UiCommand) {
        match event {
            UiCommand::Devices(_) => self.devices = Some(event),
            UiCommand::ShowWindow if self.window.is_some() => {}
            _ => self.window = Some(event),
        }
    }
}

pub struct Desktop {
    _tray: TrayIcon,
    server: IpcServer,
    pub commands: Sender<IpcCommand>,
    events: Arc<Mutex<Pending>>,
    pub refresh: Sender<()>,
    pub quitting: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    engine: Arc<BridgeEngine>,
}

impl Desktop {
    pub fn drain(&self) -> impl Iterator<Item = UiCommand> + use<> {
        let mut events = self.events.lock().unwrap();
        [events.window.take(), events.devices.take()]
            .into_iter()
            .flatten()
    }

    pub fn new(ctx: Context, engine: Arc<BridgeEngine>, start: bool) -> anyhow::Result<Self> {
        let tray = create()?;
        let (commands, rx) = bounded(32);
        let events = Arc::new(Mutex::new(Pending::default()));
        let (refresh, requests) = bounded(1);
        let send = commands.clone();
        let control = engine.clone();
        let server = IpcServer::start(move |cmd| {
            if cmd == IpcCommand::Status {
                let status = control.status();
                return IpcResponse {
                    ok: true,
                    message: status.state.zh_label(),
                    status: Some(status),
                };
            }
            let ok = send.try_send(cmd).is_ok();
            IpcResponse {
                ok,
                message: if ok {
                    "已提交控制命令"
                } else {
                    "控制队列已满，请稍后重试"
                }
                .into(),
                status: None,
            }
        })?;
        let quitting = Arc::new(AtomicBool::new(false));
        let mut desktop = Self {
            _tray: tray,
            server,
            commands,
            events: events.clone(),
            refresh,
            quitting: quitting.clone(),
            workers: vec![],
            engine: engine.clone(),
        };
        let (updates, devices) = bounded(1);
        let watcher = engine.clone();
        let done = quitting.clone();
        desktop
            .workers
            .push(
                thread::Builder::new()
                    .name("cambridge-usb".into())
                    .spawn(move || {
                        let mut previous = None;
                        let mut force = true;
                        while !done.load(Acquire) {
                            let list = watcher
                                .list_devices_cancellable(Some(&done))
                                .map_err(|e| e.to_string());
                            if done.load(Acquire) {
                                break;
                            }
                            if force || previous.as_ref() != Some(&list) {
                                previous = Some(list.clone());
                                if updates.send(list).is_err() {
                                    break;
                                }
                            }
                            force = requests.recv_timeout(Duration::from_secs(3)).is_ok();
                        }
                    })?,
            );
        if start {
            desktop.commands.try_send(IpcCommand::Start)?;
        }
        let pump = move || {
            // Serializing USB arrivals with manual commands keeps Stop authoritative.
            let mut wanted = start;
            let mut online = Vec::new();
            while !quitting.load(Acquire) {
                let command = select! {
                    recv(rx) -> cmd => match cmd { Ok(cmd) => cmd, Err(_) => break },
                    recv(MenuEvent::receiver()) -> event => match event.ok().and_then(|e| menu_command(&e.id.0)) {
                        Some(cmd) => cmd,
                        None => continue,
                    },
                    recv(TrayIconEvent::receiver()) -> event => match event {
                        Ok(TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }) => IpcCommand::ShowWindow,
                        _ => continue,
                    },
                    recv(devices) -> result => {
                        let Ok(result) = result else { break };
                        let mut restart = false;
                        if let Ok(list) = &result {
                            let cfg = engine.config();
                            let next: Vec<_> = list.iter().filter(|d| d.state.is_ready())
                                .map(|d| d.serial.clone()).collect();
                            restart = wanted && cfg.auto_reconnect && !engine.state().is_active()
                                && next.iter().any(|id| !online.contains(id)
                                    && cfg.device_serial.as_ref().is_none_or(|s| s == id));
                            online = next;
                        }
                        events.lock().unwrap().push(UiCommand::Devices(result));
                        ctx.request_repaint();
                        if restart { IpcCommand::Start } else { continue }
                    }
                };
                match command {
                    IpcCommand::ShowWindow | IpcCommand::OpenSettings => {
                        events
                            .lock()
                            .unwrap()
                            .push(if command == IpcCommand::OpenSettings {
                                UiCommand::OpenSettings
                            } else {
                                UiCommand::ShowWindow
                            });
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                        wake_window();
                    }
                    IpcCommand::Start | IpcCommand::Reconnect => {
                        wanted = true;
                        let result = if command == IpcCommand::Start {
                            engine.start()
                        } else {
                            engine.reconnect()
                        };
                        if let Err(e) = result {
                            engine.logs().error(e.to_string());
                        }
                    }
                    IpcCommand::Stop => {
                        wanted = false;
                        engine.stop();
                    }
                    IpcCommand::Quit => {
                        quitting.store(true, Release);
                        engine.request_stop();
                        engine.set_preview_active(false);
                        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        wake_window();
                    }
                    IpcCommand::Status => continue,
                }
                ctx.request_repaint();
            }
        };
        desktop.workers.push(
            thread::Builder::new()
                .name("cambridge-controls".into())
                .spawn(pump)?,
        );
        Ok(desktop)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.quitting.store(true, Release);
        self.engine.request_stop();
        let _ = self.commands.try_send(IpcCommand::Quit);
        let _ = self.refresh.try_send(());
        self.server.stop();
        for worker in self.workers.drain(..).rev() {
            let _ = worker.join();
        }
        self.engine.stop();
    }
}

#[test]
fn hidden_events_keep_latest_devices_and_settings_request() {
    let mut events = Pending::default();
    events.push(UiCommand::OpenSettings);
    for _ in 0..100 {
        events.push(UiCommand::Devices(Err("offline".into())));
        events.push(UiCommand::ShowWindow);
    }
    events.push(UiCommand::Devices(Ok(vec![])));
    assert!(matches!(events.window, Some(UiCommand::OpenSettings)));
    assert!(matches!(events.devices, Some(UiCommand::Devices(Ok(_)))));
}
