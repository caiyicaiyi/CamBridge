mod control;
mod pages;
mod theme;

use std::{
    ptr::null,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use cambridge_app::{
    ipc::{PIPE_NAME, send_ipc_command_named},
    preview_shm::PreviewShmReader,
};
use cambridge_core::{
    AndroidDevice, AppConfig, AppStatus, CameraInfo, DiagnosticsReport, IpcCommand, LogEntry,
    PipelineState, PipelineStatsSnapshot, RgbaFrame,
};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use eframe::egui::*;
use theme::*;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, WaitForSingleObject},
};

use crate::{
    icon,
    tray::{OPEN_SETTINGS_EVENT, TITLE},
};

const STATUS_INTERVAL_VISIBLE: Duration = Duration::from_millis(250);
const STATUS_INTERVAL_MINIMIZED: Duration = Duration::from_millis(500);
const LOGS_INTERVAL: Duration = Duration::from_millis(500);
const PREVIEW_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
const IPC_FAST_TIMEOUT: Duration = Duration::from_secs(2);
const IPC_DEVICES_TIMEOUT: Duration = Duration::from_secs(15);
const IPC_CAMERAS_TIMEOUT: Duration = Duration::from_secs(20);
const IPC_DIAG_TIMEOUT: Duration = Duration::from_secs(30);
const DAEMON_LOST_FAILURES: u32 = 6;
const DAEMON_LOST_WINDOW: Duration = Duration::from_millis(2500);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

struct OpenSettingsEvent(HANDLE);

// SAFETY: Win32 event handles are kernel objects valid across threads until closed.
unsafe impl Send for OpenSettingsEvent {}

impl OpenSettingsEvent {
    fn open_or_create() -> Option<Self> {
        let name = wide(OPEN_SETTINGS_EVENT);
        // SAFETY: Non-inherited auto-reset event with NUL-terminated name.
        let handle = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
        (!handle.is_null()).then_some(Self(handle))
    }

    fn take_signaled(&self) -> bool {
        // SAFETY: Valid event handle with non-blocking timeout=0.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for OpenSettingsEvent {
    fn drop(&mut self) {
        // SAFETY: Handle is uniquely owned by Self.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

enum UiRequest {
    Command(IpcCommand),
    SetPreview(bool),
    SetLogsPolling(bool),
    SetMinimized(bool),
    ListDevices,
    ListCameras(Option<String>),
    RunDiagnostics,
}

enum UiEvent {
    Status(Box<AppStatus>),
    Devices(Result<Vec<AndroidDevice>, String>),
    Cameras {
        serial: Option<String>,
        result: Result<Vec<CameraInfo>, String>,
    },
    Diagnostics(Result<DiagnosticsReport, String>),
    Logs(Vec<LogEntry>),
    Notice {
        is_error: bool,
        message: String,
    },
    DaemonLost,
}

struct IpcBridge {
    tx: Sender<UiRequest>,
    rx: Receiver<UiEvent>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl IpcBridge {
    fn start(ctx: Context, initial_logs: bool) -> anyhow::Result<Self> {
        let (tx, req_rx) = unbounded::<UiRequest>();
        let (ev_tx, rx) = bounded::<UiEvent>(64);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let worker = thread::Builder::new()
            .name("cambridge-ui-ipc".into())
            .spawn(move || {
                let mut preview_enabled = false;
                let mut logs_polling = initial_logs;
                let mut minimized = false;
                let mut last_logs: Option<Instant> = None;
                let mut last_preview: Option<Instant> = None;
                let mut failures = 0u32;
                let mut first_failure: Option<Instant> = None;

                let send_ev = |ev: UiEvent| {
                    let _ = ev_tx.try_send(ev);
                    ctx.request_repaint();
                };

                let record_ok = |failures: &mut u32, first_failure: &mut Option<Instant>| {
                    *failures = 0;
                    *first_failure = None;
                };

                let record_status_err =
                    |failures: &mut u32, first_failure: &mut Option<Instant>| -> bool {
                        *failures = failures.saturating_add(1);
                        let started = first_failure.get_or_insert_with(Instant::now);
                        *failures >= DAEMON_LOST_FAILURES && started.elapsed() >= DAEMON_LOST_WINDOW
                    };

                // Initial snapshot & device discovery on GUI open.
                match send_ipc_command_named(PIPE_NAME, &IpcCommand::Status, IPC_FAST_TIMEOUT) {
                    Ok(resp) if resp.ok => {
                        record_ok(&mut failures, &mut first_failure);
                        if let Some(status) = resp.status {
                            send_ev(UiEvent::Status(Box::new(status)));
                        }
                    }
                    _ => {
                        let _ = record_status_err(&mut failures, &mut first_failure);
                    }
                }
                let mut last_status = Some(Instant::now());

                if !stop_flag.load(Acquire)
                    && let Ok(resp) = send_ipc_command_named(
                        PIPE_NAME,
                        &IpcCommand::ListDevices,
                        IPC_DEVICES_TIMEOUT,
                    )
                {
                    if resp.ok {
                        record_ok(&mut failures, &mut first_failure);
                        send_ev(UiEvent::Devices(Ok(resp.devices.unwrap_or_default())));
                    } else {
                        send_ev(UiEvent::Devices(Err(resp.message)));
                    }
                }

                while !stop_flag.load(Acquire) {
                    let now = Instant::now();
                    let status_interval = if minimized {
                        STATUS_INTERVAL_MINIMIZED
                    } else {
                        STATUS_INTERVAL_VISIBLE
                    };
                    let mut wait = last_status
                        .map(|t| status_interval.saturating_sub(now.duration_since(t)))
                        .unwrap_or(Duration::ZERO);
                    if logs_polling {
                        let log_wait = last_logs
                            .map(|t| LOGS_INTERVAL.saturating_sub(now.duration_since(t)))
                            .unwrap_or(Duration::ZERO);
                        wait = wait.min(log_wait);
                    }
                    if preview_enabled {
                        let prev_wait = last_preview
                            .map(|t| {
                                PREVIEW_HEARTBEAT_INTERVAL.saturating_sub(now.duration_since(t))
                            })
                            .unwrap_or(Duration::ZERO);
                        wait = wait.min(prev_wait);
                    }

                    match req_rx.recv_timeout(wait.min(Duration::from_millis(100))) {
                        Ok(UiRequest::Command(cmd)) => {
                            let is_clear = cmd == IpcCommand::ClearLogs;
                            match send_ipc_command_named(PIPE_NAME, &cmd, IPC_FAST_TIMEOUT) {
                                Ok(resp) if resp.ok => {
                                    record_ok(&mut failures, &mut first_failure);
                                    if let Some(status) = resp.status {
                                        send_ev(UiEvent::Status(Box::new(status)));
                                    }
                                    if is_clear {
                                        send_ev(UiEvent::Logs(Vec::new()));
                                    }
                                }
                                Ok(resp) => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Notice {
                                        is_error: true,
                                        message: resp.message,
                                    });
                                }
                                Err(e) => {
                                    send_ev(UiEvent::Notice {
                                        is_error: true,
                                        message: format!("通信失败：{e}"),
                                    });
                                }
                            }
                            continue;
                        }
                        Ok(UiRequest::SetPreview(enabled)) => {
                            let changed = preview_enabled != enabled;
                            preview_enabled = enabled;
                            if changed
                                || (enabled
                                    && last_preview
                                        .is_none_or(|t| t.elapsed() >= PREVIEW_HEARTBEAT_INTERVAL))
                            {
                                let _ = send_ipc_command_named(
                                    PIPE_NAME,
                                    &IpcCommand::SetPreview { enabled },
                                    Duration::from_millis(500),
                                );
                                last_preview = enabled.then(Instant::now);
                            }
                            continue;
                        }
                        Ok(UiRequest::SetLogsPolling(enabled)) => {
                            let turned_on = enabled && !logs_polling;
                            logs_polling = enabled;
                            if turned_on {
                                last_logs = None;
                            }
                        }
                        Ok(UiRequest::SetMinimized(is_min)) => {
                            minimized = is_min;
                            continue;
                        }
                        Ok(UiRequest::ListDevices) => {
                            match send_ipc_command_named(
                                PIPE_NAME,
                                &IpcCommand::ListDevices,
                                IPC_DEVICES_TIMEOUT,
                            ) {
                                Ok(resp) if resp.ok => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Devices(Ok(resp.devices.unwrap_or_default())));
                                }
                                Ok(resp) => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Devices(Err(resp.message)));
                                }
                                Err(e) => {
                                    send_ev(UiEvent::Devices(Err(e.to_string())));
                                }
                            }
                            last_status = Some(Instant::now());
                            continue;
                        }
                        Ok(UiRequest::ListCameras(serial)) => {
                            match send_ipc_command_named(
                                PIPE_NAME,
                                &IpcCommand::ListCameras {
                                    serial: serial.clone(),
                                },
                                IPC_CAMERAS_TIMEOUT,
                            ) {
                                Ok(resp) if resp.ok => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Cameras {
                                        serial,
                                        result: Ok(resp.cameras.unwrap_or_default()),
                                    });
                                }
                                Ok(resp) => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Cameras {
                                        serial,
                                        result: Err(resp.message),
                                    });
                                }
                                Err(e) => {
                                    send_ev(UiEvent::Cameras {
                                        serial,
                                        result: Err(e.to_string()),
                                    });
                                }
                            }
                            last_status = Some(Instant::now());
                            continue;
                        }
                        Ok(UiRequest::RunDiagnostics) => {
                            match send_ipc_command_named(
                                PIPE_NAME,
                                &IpcCommand::RunDiagnostics,
                                IPC_DIAG_TIMEOUT,
                            ) {
                                Ok(resp) if resp.ok => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Diagnostics(Ok(resp
                                        .diagnostics
                                        .unwrap_or_default())));
                                }
                                Ok(resp) => {
                                    record_ok(&mut failures, &mut first_failure);
                                    send_ev(UiEvent::Diagnostics(Err(resp.message)));
                                }
                                Err(e) => {
                                    send_ev(UiEvent::Diagnostics(Err(e.to_string())));
                                }
                            }
                            last_status = Some(Instant::now());
                            continue;
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }

                    if stop_flag.load(Acquire) {
                        break;
                    }

                    if preview_enabled
                        && last_preview.is_none_or(|t| t.elapsed() >= PREVIEW_HEARTBEAT_INTERVAL)
                    {
                        if let Ok(resp) = send_ipc_command_named(
                            PIPE_NAME,
                            &IpcCommand::SetPreview { enabled: true },
                            Duration::from_millis(500),
                        ) && resp.ok
                        {
                            record_ok(&mut failures, &mut first_failure);
                        }
                        last_preview = Some(Instant::now());
                    }

                    if last_status.is_none_or(|t| t.elapsed() >= status_interval) {
                        match send_ipc_command_named(
                            PIPE_NAME,
                            &IpcCommand::Status,
                            IPC_FAST_TIMEOUT,
                        ) {
                            Ok(resp) if resp.ok => {
                                record_ok(&mut failures, &mut first_failure);
                                if let Some(status) = resp.status {
                                    send_ev(UiEvent::Status(Box::new(status)));
                                }
                            }
                            _ => {
                                if record_status_err(&mut failures, &mut first_failure) {
                                    send_ev(UiEvent::DaemonLost);
                                    break;
                                }
                            }
                        }
                        last_status = Some(Instant::now());
                    }

                    if logs_polling && last_logs.is_none_or(|t| t.elapsed() >= LOGS_INTERVAL) {
                        if let Ok(resp) = send_ipc_command_named(
                            PIPE_NAME,
                            &IpcCommand::GetLogs,
                            IPC_FAST_TIMEOUT,
                        ) && resp.ok
                        {
                            record_ok(&mut failures, &mut first_failure);
                            if let Some(entries) = resp.logs {
                                send_ev(UiEvent::Logs(entries));
                            }
                        }
                        last_logs = Some(Instant::now());
                    }
                }
            })?;

        Ok(Self {
            tx,
            rx,
            stop,
            worker: Some(worker),
        })
    }

    fn send(&self, req: UiRequest) {
        let _ = self.tx.send(req);
    }

    fn stop(&mut self) {
        self.stop.store(true, Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for IpcBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Launches the on-demand eframe/egui GUI process (`cambridge.exe --ui-window`).
pub fn launch_ui_window(open_settings: bool) -> anyhow::Result<()> {
    let saved = AppConfig::load_from_path(&AppConfig::default_config_path()).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([850., 540.])
            .with_min_inner_size([760., 480.])
            .with_visible(true)
            .with_icon(icon::window()),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            install(ctx);
            let initial_page = if open_settings {
                Page::Settings
            } else {
                Page::Control
            };
            let ipc = IpcBridge::start(ctx.clone(), initial_page == Page::Diagnostics)?;
            let settings_event = OpenSettingsEvent::open_or_create();
            Ok(Box::new(App {
                ipc,
                settings_event,
                saved: saved.clone(),
                draft: saved.clone(),
                cfg: saved,
                state: PipelineState::Stopped,
                stats: PipelineStatsSnapshot::default(),
                page: initial_page,
                devices: vec![],
                cameras: vec![],
                camera_busy: false,
                diagnostic_busy: false,
                report: DiagnosticsReport::default(),
                logs: vec![],
                preview_reader: None,
                preview_frame: RgbaFrame {
                    width: 0,
                    height: 0,
                    sequence: 0,
                    data: Vec::new(),
                },
                preview_active_sent: false,
                minimized_sent: false,
                synced_from_daemon: false,
                daemon_lost: false,
                closing: false,
                texture: None,
                notice: None,
                registered: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("无法启动界面：{e}"))
}

#[derive(PartialEq, Copy, Clone)]
enum Page {
    Control,
    Diagnostics,
    Settings,
}

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
enum WindowAction {
    Visible,
    Minimized,
    ExitToTray,
    QuitDaemon,
    ExitDaemonLost,
}

fn evaluate_window_action(
    close_requested: bool,
    minimized: bool,
    minimize_to_tray: bool,
    daemon_lost: bool,
) -> WindowAction {
    if daemon_lost {
        return WindowAction::ExitDaemonLost;
    }
    if close_requested {
        return if minimize_to_tray {
            WindowAction::ExitToTray
        } else {
            WindowAction::QuitDaemon
        };
    }
    if minimized {
        WindowAction::Minimized
    } else {
        WindowAction::Visible
    }
}

struct App {
    ipc: IpcBridge,
    settings_event: Option<OpenSettingsEvent>,
    saved: AppConfig,
    cfg: AppConfig,
    draft: AppConfig,
    state: PipelineState,
    stats: PipelineStatsSnapshot,
    page: Page,
    devices: Vec<AndroidDevice>,
    cameras: Vec<CameraInfo>,
    camera_busy: bool,
    diagnostic_busy: bool,
    report: DiagnosticsReport,
    logs: Vec<LogEntry>,
    preview_reader: Option<PreviewShmReader>,
    preview_frame: RgbaFrame,
    preview_active_sent: bool,
    minimized_sent: bool,
    synced_from_daemon: bool,
    daemon_lost: bool,
    closing: bool,
    texture: Option<TextureHandle>,
    notice: Option<(Color32, String)>,
    registered: bool,
}

impl App {
    fn selected_device(&self) -> Option<String> {
        self.cfg.device_serial.clone().or_else(|| {
            self.devices
                .iter()
                .find(|d| d.state.is_ready())
                .map(|d| d.serial.clone())
        })
    }

    fn sync_preview_flag(&mut self, active: bool) {
        if self.preview_active_sent != active {
            self.preview_active_sent = active;
            self.ipc.send(UiRequest::SetPreview(active));
        }
    }

    fn poll(&mut self) {
        if let Some(ev) = &self.settings_event
            && ev.take_signaled()
        {
            self.page = Page::Settings;
        }
        while let Ok(event) = self.ipc.rx.try_recv() {
            match event {
                UiEvent::Status(status) => {
                    let status = *status;
                    self.state = status.state;
                    self.stats = status.stats;
                    self.registered = status.vcam_installed;
                    if !self.synced_from_daemon {
                        self.cfg = status.config.clone();
                        self.draft = status.config;
                        self.synced_from_daemon = true;
                    }
                }
                UiEvent::Devices(Ok(list)) => {
                    let old = self.selected_device();
                    self.devices = list;
                    if old != self.selected_device() {
                        self.cameras.clear();
                    }
                }
                UiEvent::Devices(Err(e)) => {
                    self.devices.clear();
                    self.cameras.clear();
                    self.notice = Some((RED, format!("刷新设备失败：{e}")));
                }
                UiEvent::Cameras { serial, result } => {
                    self.camera_busy = false;
                    if serial != self.selected_device() {
                        continue;
                    }
                    match result {
                        Ok(list) => {
                            self.notice = Some((GRAY, format!("已发现 {} 个摄像头", list.len())));
                            self.cameras = list;
                        }
                        Err(e) => self.notice = Some((RED, format!("刷新摄像头失败：{e}"))),
                    }
                }
                UiEvent::Diagnostics(result) => {
                    self.diagnostic_busy = false;
                    match result {
                        Ok(report) => self.report = report,
                        Err(e) => self.notice = Some((RED, format!("诊断失败：{e}"))),
                    }
                }
                UiEvent::Logs(entries) => {
                    self.logs = entries;
                }
                UiEvent::Notice { is_error, message } => {
                    self.notice = Some((if is_error { RED } else { BLUE }, message));
                }
                UiEvent::DaemonLost => {
                    self.daemon_lost = true;
                }
            }
        }
    }

    fn command(&mut self, cmd: IpcCommand) {
        self.ipc.send(UiRequest::Command(cmd));
    }

    fn clear_preview_texture(&mut self) {
        self.texture = None;
        if let Some(reader) = self.preview_reader.as_mut() {
            reader.reset_last_seq();
        }
    }

    fn navigation(&mut self, ctx: &Context) {
        SidePanel::left("nav")
            .exact_width(168.)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(Color32::from_gray(237)).inner_margin(12))
            .show(ctx, |ui| {
                ui.add_space(9.);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(28., 28.), Sense::hover());
                    ui.painter().rect_filled(rect, 7, BLUE);
                    ui.painter()
                        .circle_stroke(rect.center(), 6.5, (2., Color32::WHITE));
                    ui.painter()
                        .circle_filled(rect.center() + vec2(8., -8.), 1.5, Color32::WHITE);
                    ui.label(RichText::new("CamBridge").size(18.).strong());
                });
                ui.add_space(18.);
                for (page, title) in [
                    (Page::Control, "控制与预览"),
                    (Page::Diagnostics, "诊断与日志"),
                    (Page::Settings, "设置"),
                ] {
                    let active = page == self.page;
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::click());
                    if active || response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            6,
                            if active { Color32::WHITE } else { CANVAS },
                        );
                    }
                    if active {
                        ui.painter().rect_filled(
                            Rect::from_center_size(
                                rect.left_center() + vec2(2., 0.),
                                vec2(3., 18.),
                            ),
                            2,
                            BLUE,
                        );
                    }
                    ui.painter().text(
                        rect.left_center() + vec2(16., 0.),
                        Align2::LEFT_CENTER,
                        title,
                        FontId::proportional(15.),
                        if active { BLUE } else { Color32::from_gray(40) },
                    );
                    if response.clicked() && self.page != page {
                        self.page = page;
                        self.ipc
                            .send(UiRequest::SetLogsPolling(page == Page::Diagnostics));
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.small(format!("CamBridge   v{}", env!("CARGO_PKG_VERSION")));
                    ui.label("手机虚拟摄像头");
                });
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll();
        let (close_requested, minimized) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.viewport().minimized.unwrap_or(false),
            )
        });
        let action = evaluate_window_action(
            close_requested,
            minimized,
            self.cfg.minimize_to_tray,
            self.daemon_lost,
        );
        match action {
            WindowAction::ExitToTray => {
                if !self.closing {
                    self.closing = true;
                    let _ = send_ipc_command_named(
                        PIPE_NAME,
                        &IpcCommand::SetPreview { enabled: false },
                        Duration::from_millis(300),
                    );
                }
                self.clear_preview_texture();
                return;
            }
            WindowAction::QuitDaemon => {
                if !self.closing {
                    self.closing = true;
                    let _ = send_ipc_command_named(
                        PIPE_NAME,
                        &IpcCommand::Quit,
                        Duration::from_millis(500),
                    );
                }
                self.clear_preview_texture();
                return;
            }
            WindowAction::ExitDaemonLost => {
                if !self.closing {
                    self.closing = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                self.clear_preview_texture();
                return;
            }
            WindowAction::Minimized => {
                if !self.minimized_sent {
                    self.minimized_sent = true;
                    self.ipc.send(UiRequest::SetMinimized(true));
                }
                self.sync_preview_flag(false);
                self.clear_preview_texture();
                ctx.request_repaint_after(Duration::from_millis(500));
                return;
            }
            WindowAction::Visible => {
                if self.minimized_sent {
                    self.minimized_sent = false;
                    self.ipc.send(UiRequest::SetMinimized(false));
                }
            }
        }

        self.navigation(ctx);
        let state = self.state.clone();
        let streaming = matches!(state, PipelineState::Running { .. });
        if self.page == Page::Control {
            self.stats(ctx);
        }
        CentralPanel::default()
            .frame(Frame::new().fill(CANVAS).inner_margin(16))
            .show(ctx, |ui| {
                if let Some((color, msg)) = &self.notice {
                    let close = ui
                        .horizontal(|ui| {
                            let close = ui.small_button("×").clicked();
                            ui.add(Label::new(RichText::new(msg).color(*color)).truncate())
                                .on_hover_text(msg);
                            close
                        })
                        .inner;
                    if close {
                        self.notice = None;
                    }
                }
                match self.page {
                    Page::Control => self.control(ui, &state),
                    Page::Diagnostics => self.diagnostics(ui),
                    Page::Settings => self.settings(ui),
                }
            });

        let active = self.cfg.preview && self.page == Page::Control && streaming;
        self.sync_preview_flag(active);
        if !active {
            self.clear_preview_texture();
        }
        ctx.request_repaint_after(Duration::from_millis(if active { 33 } else { 250 }));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.sync_preview_flag(false);
        self.ipc.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_action_exits_to_tray_or_quits_daemon_or_handles_daemon_loss() {
        assert_eq!(
            evaluate_window_action(false, false, true, false),
            WindowAction::Visible
        );
        assert_eq!(
            evaluate_window_action(false, true, true, false),
            WindowAction::Minimized
        );
        assert_eq!(
            evaluate_window_action(true, false, true, false),
            WindowAction::ExitToTray
        );
        assert_eq!(
            evaluate_window_action(true, false, false, false),
            WindowAction::QuitDaemon
        );
        assert_eq!(
            evaluate_window_action(false, false, true, true),
            WindowAction::ExitDaemonLost
        );
    }
}
