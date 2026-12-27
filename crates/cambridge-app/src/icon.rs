const SIZE: u32 = 32;

pub fn rgba() -> (Vec<u8>, u32, u32) {
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    // Four samples per axis keep the small ring and rounded corners smooth.
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (mut inside, mut white) = (0, 0);
            for j in 0..4 {
                for i in 0..4 {
                    let u = x as f32 + (i as f32 + 0.5) / 4. - 16.;
                    let v = y as f32 + (j as f32 + 0.5) / 4. - 16.;
                    if (u.abs() - 9.).max(0.).hypot((v.abs() - 9.).max(0.)) <= 7. {
                        inside += 1;
                        if (6.0..=8.8).contains(&u.hypot(v - 1.)) || (u - 9.5).hypot(v + 9.) <= 1.7
                        {
                            white += 1;
                        }
                    }
                }
            }
            for base in [0, 103, 192] {
                rgba.push((base + (255 - base) * white / inside.max(1)) as u8);
            }
            rgba.push(((inside * 255 + 8) / 16) as u8);
        }
    }
    (rgba, SIZE, SIZE)
}

#[allow(dead_code)]
pub fn window() -> eframe::egui::IconData {
    let (rgba, width, height) = rgba();
    eframe::egui::IconData {
        rgba,
        width,
        height,
    }
}

pub fn tray() -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    let (rgba, width, height) = rgba();
    tray_icon::Icon::from_rgba(rgba, width, height)
}

#[test]
fn icon_contains_blue_white_and_transparency() {
    let (pixels, width, height) = rgba();
    assert_eq!((width, height, pixels.len()), (32, 32, 4096));
    assert_eq!(pixels[3], 0);
    for color in [[0, 103, 192, 255], [255; 4]] {
        assert!(pixels.as_chunks::<4>().0.contains(&color));
    }
}
