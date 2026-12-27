use eframe::egui::*;
use std::path::Path;

pub const BLUE: Color32 = Color32::from_rgb(0, 103, 192);
pub const GREEN: Color32 = Color32::from_rgb(16, 124, 16);
pub const AMBER: Color32 = Color32::from_rgb(193, 156, 0);
pub const RED: Color32 = Color32::from_rgb(196, 43, 28);
pub const GRAY: Color32 = Color32::from_gray(102);
pub const CANVAS: Color32 = Color32::from_gray(243);

fn font(root: &Path) -> Option<Vec<u8>> {
    [
        "msyh.ttc",
        "msyh.ttf",
        "simhei.ttf",
        "Deng.ttf",
        "simsun.ttc",
    ]
    .into_iter()
    .find_map(|name| std::fs::read(root.join(name)).ok())
}

pub fn install(ctx: &Context) {
    let root = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    if let Some(bytes) = font(&Path::new(&root).join("Fonts")) {
        let mut fonts = FontDefinitions::default();
        fonts
            .font_data
            .insert("中文".into(), FontData::from_owned(bytes).into());
        fonts
            .families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .insert(0, "中文".into());
        fonts
            .families
            .get_mut(&FontFamily::Monospace)
            .unwrap()
            .push("中文".into());
        ctx.set_fonts(fonts);
    }
    ctx.set_theme(Theme::Light);
    ctx.style_mut(|s| {
        s.visuals = Visuals::light();
        s.visuals.panel_fill = CANVAS;
        s.visuals.selection.bg_fill = Color32::from_rgb(206, 230, 250);
        s.visuals.selection.stroke = Stroke::new(1_f32, BLUE);
        s.visuals.widgets.inactive.weak_bg_fill = Color32::from_gray(249);
        s.visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, Color32::from_gray(217));
        s.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(233, 242, 250);
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, BLUE);
        s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(35);
        s.spacing.item_spacing = vec2(9., 9.);
        s.spacing.button_padding = vec2(10., 4.);
        s.spacing.interact_size.y = 28.;
        for t in [TextStyle::Body, TextStyle::Button] {
            s.text_styles.insert(t, FontId::proportional(14.));
        }
    });
}

pub fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(Color32::WHITE)
        .stroke((1., Color32::from_gray(229)))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

pub fn primary(ui: &mut Ui, text: &str) -> bool {
    ui.add(
        Button::new(RichText::new(text).color(Color32::WHITE))
            .fill(BLUE)
            .min_size(vec2(108., 32.)),
    )
    .clicked()
}

#[test]
fn missing_font_directory_falls_back() {
    assert!(font(Path::new("nonexistent-cambridge-fonts")).is_none());
}
