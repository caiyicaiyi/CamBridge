use super::*;
use cambridge_core::{Rotation, ScaleMode};

fn select<T: PartialEq>(
    ui: &mut Ui,
    id: &str,
    width: f32,
    value: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(&T) -> String,
) {
    ComboBox::from_id_salt(id)
        .width(width)
        .truncate()
        .selected_text(label(value))
        .show_ui(ui, |ui| {
            for item in options {
                let text = label(&item);
                ui.selectable_value(value, item, text);
            }
        });
}

impl App {
    pub(super) fn stats(&self, ctx: &Context) {
        let s = &self.stats;
        TopBottomPanel::bottom("metrics")
            .frame(Frame::new().fill(Color32::WHITE).inner_margin(10))
            .show(ctx, |ui| {
                let data = [
                    ("输入 FPS", format!("{:.1}", s.input_fps)),
                    ("输出 FPS", format!("{:.1}", s.output_fps)),
                    ("已输出帧", s.frames_written.to_string()),
                    ("丢帧", s.frames_dropped.to_string()),
                    ("处理延迟", format!("{:.2} ms", s.last_latency_ms)),
                    ("重连次数", s.reconnect_count.to_string()),
                ];
                ui.columns(6, |cols| {
                    for (col, (label, value)) in cols.iter_mut().zip(data) {
                        col.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.;
                            ui.label(RichText::new(label).size(12.).color(GRAY));
                            ui.add(Label::new(RichText::new(&value).size(16.).strong()).truncate())
                                .on_hover_text(value);
                        });
                    }
                });
            });
    }

    pub(super) fn control(&mut self, ui: &mut Ui, state: &PipelineState) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let color = match state {
                    PipelineState::Running { .. } => GREEN,
                    PipelineState::Stopped => GRAY,
                    PipelineState::Error { .. } => RED,
                    _ => AMBER,
                };
                ui.allocate_ui(vec2(ui.available_width() - 225., 44.), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.;
                        let text = state.zh_label();
                        ui.add(
                            Label::new(RichText::new(format!("●  {text}")).size(15.).color(color))
                                .truncate(),
                        )
                        .on_hover_text(text);
                        ui.label(
                            RichText::new(if self.registered {
                                "OBS Virtual Camera   ·   已注册"
                            } else {
                                "OBS Virtual Camera   ·   未注册"
                            })
                            .size(12.)
                            .color(if self.registered {
                                GRAY
                            } else {
                                RED
                            }),
                        );
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(
                        ui,
                        if state.is_active() {
                            "停止摄像头"
                        } else {
                            "启动摄像头"
                        },
                    ) {
                        self.command(if state.is_active() {
                            IpcCommand::Stop
                        } else {
                            IpcCommand::Start
                        });
                    }
                    if ui.button("重新连接").clicked() {
                        self.command(IpcCommand::Reconnect);
                    }
                });
            });
        });
        let old = self.cfg.clone();
        card(ui, |ui| {
            self.sources(ui);
            self.format(ui);
            ui.separator();
            ui.horizontal(|ui| {
                let t = &mut self.cfg.transform;
                ui.checkbox(&mut t.mirror_horizontal, "水平镜像");
                ui.add_space(12.);
                ui.label("旋转");
                select(
                    ui,
                    "rotation",
                    85.,
                    &mut t.rotation,
                    [
                        Rotation::Deg0,
                        Rotation::Deg90,
                        Rotation::Deg180,
                        Rotation::Deg270,
                    ],
                    |r| format!("{}°", r.degrees()),
                );
                ui.add_space(12.);
                ui.label("缩放模式");
                select(
                    ui,
                    "scale",
                    130.,
                    &mut t.scale_mode,
                    [ScaleMode::Fit, ScaleMode::Fill, ScaleMode::Stretch],
                    |s| {
                        match s {
                            ScaleMode::Fit => "等比例适应",
                            ScaleMode::Fill => "裁剪填充",
                            ScaleMode::Stretch => "拉伸",
                        }
                        .into()
                    },
                );
            });
        });
        card(ui, |ui| {
            ui.checkbox(
                &mut self.cfg.preview,
                "开启实时预览（关闭可降低 CPU/GPU 占用）",
            );
            if self.cfg.preview {
                self.preview(ui, matches!(state, PipelineState::Running { .. }));
            }
        });
        if old != self.cfg {
            self.save_controls(old, state.is_active());
        }
    }

    fn sources(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_sized([70., 28.], Label::new("安卓设备"));
            let old = self.cfg.device_serial.clone();
            let list = &self.devices;
            select(
                ui,
                "devices",
                ui.available_width() - 117.,
                &mut self.cfg.device_serial,
                std::iter::once(None).chain(list.iter().map(|d| Some(d.serial.clone()))),
                |id| match id {
                    None => list
                        .iter()
                        .find(|d| d.state.is_ready())
                        .map(|d| format!("自动 · {}", d.display_label()))
                        .unwrap_or("自动选择在线设备".into()),
                    Some(id) => list
                        .iter()
                        .find(|d| &d.serial == id)
                        .map(cambridge_app::diagnostics::device_summary)
                        .unwrap_or_else(|| format!("{id} · 离线")),
                },
            );
            if self.cfg.device_serial != old {
                self.cameras.clear();
            }
            if ui.add_sized([106., 28.], Button::new("刷新设备")).clicked() {
                self.ipc.send(UiRequest::ListDevices);
            }
        });
        ui.horizontal(|ui| {
            ui.add_sized([70., 28.], Label::new("摄像头"));
            let list = &self.cameras;
            select(
                ui,
                "cameras",
                ui.available_width() - 117.,
                &mut self.cfg.camera_id,
                list.iter().map(|c| c.id.clone()),
                |id| {
                    list.iter()
                        .find(|c| &c.id == id)
                        .map(CameraInfo::display_label)
                        .unwrap_or_else(|| format!("摄像头 {id} · 请刷新列表"))
                },
            );
            let idle = !self.camera_busy;
            if ui
                .add_enabled(
                    idle,
                    Button::new(if idle {
                        "刷新摄像头"
                    } else {
                        "查询中…"
                    })
                    .min_size(vec2(106., 28.)),
                )
                .clicked()
            {
                self.camera_busy = true;
                self.ipc
                    .send(UiRequest::ListCameras(self.selected_device()));
            }
        });
    }

    fn format(&mut self, ui: &mut Ui) {
        let cfg = &mut self.cfg;
        let mut sizes = vec![(1920, 1080), (1280, 720), (2560, 1440), (3840, 2160)];
        if let Some(camera) = self.cameras.iter().find(|c| c.id == cfg.camera_id) {
            for s in &camera.supported_sizes {
                let size = (s.width, s.height);
                if !sizes.contains(&size) {
                    sizes.push(size);
                }
            }
        }
        ui.horizontal(|ui| {
            ui.add_sized([70., 28.], Label::new("分辨率"));
            let mut size = (cfg.width, cfg.height);
            select(ui, "size", 140., &mut size, sizes, |(w, h)| {
                format!("{w}x{h}")
            });
            (cfg.width, cfg.height) = size;
            ui.label("帧率");
            select(ui, "fps", 80., &mut cfg.fps, [15, 24, 30, 60], |n| {
                n.to_string()
            });
            ui.label("码率");
            select(
                ui,
                "bitrate",
                116.,
                &mut cfg.bitrate,
                [8, 12, 16, 24].map(|n| n * 1_000_000),
                |n| format!("{} Mbps", *n as f64 / 1e6),
            );
        });
    }

    fn save_controls(&mut self, old: AppConfig, running: bool) {
        // Persist only fields edited here, so unrelated command-line overrides remain transient.
        let mut next = self.saved.clone();
        let cfg = &self.cfg;
        macro_rules! changed {
            ($($field:ident).+) => {if old.$($field).+ != cfg.$($field).+ {next.$($field).+ = cfg.$($field).+.clone();}};
        }
        changed!(device_serial);
        changed!(camera_id);
        if old.resolution() != cfg.resolution() {
            (next.width, next.height) = (cfg.width, cfg.height);
        }
        changed!(fps);
        changed!(bitrate);
        let capture = old.resolution() != cfg.resolution()
            || old.fps != cfg.fps
            || old.bitrate != cfg.bitrate
            || old.device_serial != cfg.device_serial
            || old.camera_id != cfg.camera_id;
        changed!(preview);
        changed!(transform.rotation);
        changed!(transform.mirror_horizontal);
        changed!(transform.scale_mode);
        let result = cfg
            .validate()
            .and_then(|_| next.save_to_path(&AppConfig::default_config_path()));
        if let Err(e) = result {
            self.cfg = old;
            self.notice = Some((RED, format!("无法保存参数：{e}")));
            return;
        }
        if old.transform != cfg.transform && !capture && old.preview == cfg.preview {
            self.ipc
                .send(UiRequest::Command(IpcCommand::UpdateTransform {
                    transform: cfg.transform,
                }));
        } else {
            self.ipc.send(UiRequest::Command(IpcCommand::ApplyConfig {
                config: Box::new(cfg.clone()),
                reconnect: false,
            }));
        }
        self.saved = next;
        if running && capture {
            self.notice = Some((BLUE, "参数已保存，重新连接后生效".into()));
        }
    }

    fn preview(&mut self, ui: &mut Ui, streaming: bool) {
        let (rect, _) =
            ui.allocate_exact_size(ui.available_size().max(vec2(1., 1.)), Sense::hover());
        ui.painter().rect_filled(rect, 5, Color32::from_gray(27));
        if streaming {
            if self.preview_reader.is_none() {
                self.preview_reader = PreviewShmReader::open().ok();
            }
            if let Some(reader) = self.preview_reader.as_mut()
                && reader.read_into(&mut self.preview_frame)
            {
                let image = ColorImage::from_rgba_unmultiplied(
                    [
                        self.preview_frame.width as usize,
                        self.preview_frame.height as usize,
                    ],
                    &self.preview_frame.data,
                );
                if let Some(texture) = &mut self.texture {
                    texture.set(image, TextureOptions::LINEAR);
                } else {
                    self.texture = Some(ui.ctx().load_texture(
                        "preview",
                        image,
                        TextureOptions::LINEAR,
                    ));
                }
            }
        }
        if streaming && let Some(t) = &self.texture {
            let size = t.size_vec2();
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            ui.painter().image(
                t.id(),
                Rect::from_center_size(rect.center(), size * scale),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        } else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "等待视频输入",
                FontId::proportional(13.),
                Color32::WHITE,
            );
        }
    }
}
