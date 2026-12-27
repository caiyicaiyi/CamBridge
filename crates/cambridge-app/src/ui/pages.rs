use super::*;
use cambridge_app::autostart;
use cambridge_core::{DiagnosticSeverity, LogLevel};
use std::path::PathBuf;

impl App {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            let idle = !self.diagnostic_busy;
            if ui
                .add_enabled(
                    idle,
                    Button::new(if idle {
                        "运行环境诊断"
                    } else {
                        "正在检查…"
                    }),
                )
                .clicked()
            {
                self.diagnostic_busy = true;
                self.ipc.send(UiRequest::RunDiagnostics);
            }
            ScrollArea::vertical()
                .id_salt("checks")
                .max_height(ui.available_height() * 0.42)
                .show(ui, |ui| {
                    for check in &self.report.checks {
                        let (tag, color) = match check.severity {
                            DiagnosticSeverity::Ok => ("[正常]", GREEN),
                            DiagnosticSeverity::Warning => ("[警告]", AMBER),
                            DiagnosticSeverity::Error => ("[错误]", RED),
                        };
                        ui.horizontal_top(|ui| {
                            ui.colored_label(color, tag);
                            ui.label(format!("{}　{}", check.name, check.detail));
                        });
                    }
                });
        });
        card(ui, |ui| {
            let mut copy = false;
            ui.horizontal(|ui| {
                ui.strong("运行日志");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("清空日志").clicked() {
                        self.logs.clear();
                        self.command(IpcCommand::ClearLogs);
                    }
                    copy = ui.button("复制全部日志").clicked();
                });
            });
            let mut lines = Vec::new();
            ScrollArea::vertical()
                .id_salt("logs")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for entry in &self.logs {
                        let (level, color) = match entry.level {
                            LogLevel::Info => ("信息", GRAY),
                            LogLevel::Warn => ("警告", AMBER),
                            LogLevel::Error => ("错误", RED),
                        };
                        let t = entry.timestamp_ms / 1000;
                        let line = format!(
                            "{:02}:{:02}:{:02} UTC  [{}]  {}",
                            t / 3600 % 24,
                            t / 60 % 60,
                            t % 60,
                            level,
                            entry.message
                        );
                        ui.colored_label(color, &line);
                        if copy {
                            lines.push(line);
                        }
                    }
                });
            if copy {
                ui.ctx().copy_text(lines.join("\r\n"));
            }
        });
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            card(ui, |ui| {
                ui.strong("启动与后台运行");
                ui.checkbox(
                    &mut self.draft.auto_start_on_launch,
                    "启动软件时自动连接并输出",
                );
                ui.checkbox(&mut self.draft.auto_reconnect, "USB 断开后自动重连");
                ui.checkbox(
                    &mut self.draft.minimize_to_tray,
                    "关闭窗口时隐藏到系统托盘（保持后台输出）",
                );
                ui.checkbox(
                    &mut self.draft.launch_on_startup,
                    "开机自动启动（后台托盘模式）",
                );
                ui.checkbox(
                    &mut self.draft.hardware_decode,
                    "启用硬件解码 (D3D11VA，默认关闭以防独显耗电)",
                );
            });
            card(ui, |ui| {
                ui.strong("外部工具");
                path_edit(ui, "ADB 路径", &mut self.draft.adb_path);
                path_edit(ui, "scrcpy-server 路径", &mut self.draft.scrcpy_server_path);
                path_edit(ui, "FFmpeg 路径", &mut self.draft.ffmpeg_path);
            });
            ui.horizontal(|ui| {
                if primary(ui, "保存设置") {
                    self.notice = Some(match self.save_settings() {
                        Ok(()) => (
                            GREEN,
                            "设置已保存，硬件解码和工具路径将在下次连接时生效".into(),
                        ),
                        Err(e) => (RED, format!("保存设置失败：{e}")),
                    });
                }
                if ui.button("恢复默认").clicked() {
                    self.draft = AppConfig::default();
                    self.notice = Some((BLUE, "已恢复本页默认值，点击保存设置后生效".into()));
                }
            });
        });
    }

    fn save_settings(&mut self) -> cambridge_core::Result<()> {
        let mut next = self.saved.clone();
        let mut runtime = self.cfg.clone();
        for cfg in [&mut next, &mut runtime] {
            cfg.auto_start_on_launch = self.draft.auto_start_on_launch;
            cfg.auto_reconnect = self.draft.auto_reconnect;
            cfg.minimize_to_tray = self.draft.minimize_to_tray;
            cfg.launch_on_startup = self.draft.launch_on_startup;
            cfg.hardware_decode = self.draft.hardware_decode;
            cfg.adb_path = self.draft.adb_path.clone();
            cfg.scrcpy_server_path = self.draft.scrcpy_server_path.clone();
            cfg.ffmpeg_path = self.draft.ffmpeg_path.clone();
        }
        let path = AppConfig::default_config_path();
        next.save_to_path(&path)?;
        if let Err(e) = autostart::set_autostart_enabled(next.launch_on_startup) {
            self.saved.save_to_path(&path)?;
            return Err(e);
        }
        self.ipc.send(UiRequest::Command(IpcCommand::ApplyConfig {
            config: Box::new(runtime.clone()),
            reconnect: false,
        }));
        self.cfg = runtime;
        self.saved = next;
        Ok(())
    }
}

fn path_edit(ui: &mut Ui, name: &str, path: &mut Option<PathBuf>) {
    ui.horizontal(|ui| {
        ui.add_sized([138., 28.], Label::new(name));
        let mut value = path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        if ui
            .add(
                TextEdit::singleline(&mut value)
                    .hint_text("留空则自动发现")
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            *path = (!value.is_empty()).then(|| value.into());
        }
    });
}
