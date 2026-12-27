mod control;
mod pages;
mod theme;

use crate::{
    icon,
    tray::{Desktop, TITLE, UiCommand},
};
use cambridge_app::BridgeEngine;
use cambridge_core::{
    AndroidDevice, AppConfig, CameraInfo, DiagnosticsReport, IpcCommand, PipelineState,
};
use eframe::egui::*;
use std::{
    sync::{Arc, atomic::Ordering},
    thread::JoinHandle,
    time::Duration,
};
use theme::*;

fn release_private_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pid = 0;
    // SAFETY: the buffer has one writable entry. An Explorer launch creates a
    // private console. Leave shared shells and every non-GUI CLI mode alone.
    unsafe {
        if GetConsoleProcessList(&mut pid, 1) == 1 && pid == std::process::id() {
            FreeConsole();
        }
    }
}

pub fn launch_desktop(
    engine: Arc<BridgeEngine>,
    saved: AppConfig,
    start: bool,
    tray: bool,
) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([850., 540.])
            .with_min_inner_size([760., 480.])
            .with_visible(!tray)
            .with_icon(icon::window()),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            install(ctx);
            let cfg = engine.config();
            let desktop = Desktop::new(
                ctx.clone(),
                engine.clone(),
                start || cfg.auto_start_on_launch,
            )?;
            release_private_console();
            Ok(Box::new(App {
                desktop,
                engine,
                saved,
                draft: cfg.clone(),
                cfg,
                window: WindowState {
                    hidden: tray,
                    first: true,
                },
                page: Page::Control,
                devices: vec![],
                cameras: vec![],
                camera_job: None,
                diagnostic_job: None,
                report: DiagnosticsReport::default(),
                texture: None,
                notice: None,
                registered: cambridge_vcam::is_obs_virtual_camera_installed(),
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

struct WindowState {
    hidden: bool,
    first: bool,
}
impl WindowState {
    fn update(&mut self, ctx: &Context, to_tray: bool, quitting: bool) -> bool {
        let (close, minimized) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.viewport().minimized.unwrap_or(false),
            )
        });
        if quitting || (close && !to_tray) {
            return false;
        }
        if close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hidden = true;
        }
        // eframe shows the root window after painting its first frame.
        if self.hidden && (close || self.first) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        self.first = false;
        !self.hidden && !minimized
    }
}

type CameraJob = JoinHandle<(Option<String>, cambridge_core::Result<Vec<CameraInfo>>)>;
struct App {
    desktop: Desktop,
    engine: Arc<BridgeEngine>,
    saved: AppConfig,
    cfg: AppConfig,
    draft: AppConfig,
    window: WindowState,
    page: Page,
    devices: Vec<AndroidDevice>,
    cameras: Vec<CameraInfo>,
    camera_job: Option<CameraJob>,
    diagnostic_job: Option<JoinHandle<DiagnosticsReport>>,
    report: DiagnosticsReport,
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

    fn poll(&mut self) {
        for event in self.desktop.drain() {
            match event {
                UiCommand::ShowWindow | UiCommand::OpenSettings => {
                    self.window.hidden = false;
                    if matches!(event, UiCommand::OpenSettings) {
                        self.page = Page::Settings;
                    }
                }
                UiCommand::Devices(Ok(list)) => {
                    let old = self.selected_device();
                    self.devices = list;
                    if old != self.selected_device() {
                        self.cameras.clear();
                    }
                }
                UiCommand::Devices(Err(e)) => {
                    self.devices.clear();
                    self.cameras.clear();
                    self.notice = Some((RED, format!("刷新设备失败：{e}")));
                }
            }
        }
        if self
            .camera_job
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            match self.camera_job.take().unwrap().join() {
                Ok((id, _)) if id != self.selected_device() => (),
                Ok((_, Ok(list))) => {
                    self.notice = Some((GRAY, format!("已发现 {} 个摄像头", list.len())));
                    self.cameras = list;
                }
                Ok((_, Err(e))) => self.notice = Some((RED, format!("刷新摄像头失败：{e}"))),
                Err(_) => self.notice = Some((RED, "摄像头查询异常退出".into())),
            }
        }
        if self
            .diagnostic_job
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            self.registered = cambridge_vcam::is_obs_virtual_camera_installed();
            match self.diagnostic_job.take().unwrap().join() {
                Ok(report) => self.report = report,
                Err(_) => self.notice = Some((RED, "诊断异常退出".into())),
            }
        }
    }

    fn command(&mut self, cmd: IpcCommand) {
        if self.desktop.commands.try_send(cmd).is_err() {
            self.notice = Some((RED, "控制队列已满，请稍后重试".into()));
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
                    if response.clicked() {
                        self.page = page;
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
        let quitting = self.desktop.quitting.load(Ordering::Acquire);
        let visible = self.window.update(ctx, self.cfg.minimize_to_tray, quitting);
        if !visible {
            self.engine.set_preview_active(false);
            self.texture = None;
            return;
        }
        self.navigation(ctx);
        let state = self.engine.state();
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
        let active = visible && self.cfg.preview && self.page == Page::Control;
        self.engine.set_preview_active(active);
        if !active || !streaming {
            self.texture = None;
        }
        ctx.request_repaint_after(Duration::from_millis(if active && streaming {
            33
        } else {
            250
        }));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.desktop.quitting.store(true, Ordering::Release);
        self.engine.request_stop();
        self.engine.set_preview_active(false);
        let _ = self.desktop.commands.try_send(IpcCommand::Quit);
        if let Some(job) = self.camera_job.take() {
            let _ = job.join();
        }
        if let Some(job) = self.diagnostic_job.take() {
            let _ = job.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minimized_window_disables_preview_until_restored() {
        let ctx = Context::default();
        let mut window = WindowState {
            hidden: false,
            first: true,
        };
        for minimized in [false, true, false] {
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .minimized = Some(minimized);
            let _ = ctx.run(input, |ctx| {
                assert_eq!(window.update(ctx, true, false), !minimized)
            });
        }
    }

    #[test]
    fn tray_close_cancels_and_disables_preview_but_quit_does_not_cancel() {
        for (tray, quitting, hide) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            let mut window = WindowState {
                hidden: false,
                first: false,
            };
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .events
                .push(ViewportEvent::Close);
            let output =
                Context::default().run(input, |ctx| assert!(!window.update(ctx, tray, quitting)));
            let cmds = &output.viewport_output[&ViewportId::ROOT].commands;
            assert_eq!(cmds.contains(&ViewportCommand::CancelClose), hide);
            assert_eq!(cmds.contains(&ViewportCommand::Visible(false)), hide);
            assert_eq!(window.hidden, hide);
        }
    }
}
