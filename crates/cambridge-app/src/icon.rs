use eframe::egui::IconData;

const SIZE: u32 = 32;

pub fn window() -> IconData {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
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
    IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

pub fn tray() -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    tray_icon::Icon::from_rgba(window().rgba, SIZE, SIZE)
}

#[test]
fn icon_contains_blue_white_and_transparency() {
    let icon = window();
    assert_eq!((icon.width, icon.height, icon.rgba.len()), (32, 32, 4096));
    assert_eq!(icon.rgba[3], 0);
    for color in [[0, 103, 192, 255], [255; 4]] {
        assert!(icon.rgba.as_chunks::<4>().0.contains(&color));
    }
}
