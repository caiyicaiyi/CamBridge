use super::*;

fn fixture() -> Nv12Frame {
    Nv12Frame::new(4, 2, 123, 456, vec![1, 2, 3, 4, 5, 6, 7, 8, 11, 12, 13, 14]).unwrap()
}

#[test]
fn rotation_mirror_and_identity_preserve_chroma_pairs() {
    use Rotation::*;
    let mut processor = Nv12Processor::new();
    let src = fixture();
    let mut dst = Nv12Frame::new_zeroed(2, 2, 0, 0).unwrap();
    for (rotation, mirror_horizontal, y, uv) in [
        (Deg0, false, [1, 2, 3, 4, 5, 6, 7, 8], [11, 12, 13, 14]),
        (Deg0, true, [4, 3, 2, 1, 8, 7, 6, 5], [13, 14, 11, 12]),
        (Deg90, false, [5, 1, 6, 2, 7, 3, 8, 4], [11, 12, 13, 14]),
        (Deg90, true, [1, 5, 2, 6, 3, 7, 4, 8], [11, 12, 13, 14]),
        (Deg180, false, [8, 7, 6, 5, 4, 3, 2, 1], [13, 14, 11, 12]),
        (Deg270, false, [4, 8, 3, 7, 2, 6, 1, 5], [13, 14, 11, 12]),
    ] {
        let target = if matches!(rotation, Deg90 | Deg270) {
            Resolution::new(2, 4)
        } else {
            Resolution::new(4, 2)
        };
        processor
            .process(
                &src,
                target,
                TransformConfig {
                    rotation,
                    mirror_horizontal,
                    ..Default::default()
                },
                &mut dst,
            )
            .unwrap();
        assert_eq!(dst.y_plane(), y);
        assert_eq!(dst.uv_plane(), uv);
        assert_eq!((dst.timestamp_ns, dst.sequence), (123, 456));
    }
}

#[test]
fn fit_uses_neutral_bars_and_stretch_replaces_them() {
    let mut p = Nv12Processor::new();
    let mut dst = fixture();
    let target = Resolution::new(4, 6);
    p.process(&fixture(), target, TransformConfig::default(), &mut dst)
        .unwrap();
    assert_eq!(&dst.y_plane()[..8], &[16; 8]);
    assert_eq!(&dst.y_plane()[8..16], fixture().y_plane());
    assert_eq!(&dst.y_plane()[16..], &[16; 8]);
    assert_eq!(
        dst.uv_plane(),
        [128, 128, 128, 128, 11, 12, 13, 14, 128, 128, 128, 128]
    );
    p.process(
        &fixture(),
        target,
        TransformConfig {
            scale_mode: ScaleMode::Stretch,
            ..Default::default()
        },
        &mut dst,
    )
    .unwrap();
    assert_eq!(&dst.y_plane()[..12], &[1, 2, 3, 4].repeat(3));
    assert_eq!(dst.uv_plane(), fixture().uv_plane().repeat(3));
}

#[test]
fn fill_crops_center_and_preserves_uv() {
    let src = Nv12Frame::new(8, 2, 0, 0, (0..24).collect()).unwrap();
    let mut dst = fixture();
    Nv12Processor::new()
        .process(
            &src,
            Resolution::new(4, 2),
            TransformConfig {
                scale_mode: ScaleMode::Fill,
                ..Default::default()
            },
            &mut dst,
        )
        .unwrap();
    assert_eq!(dst.data, [2, 3, 4, 5, 10, 11, 12, 13, 18, 19, 20, 21]);
}

#[test]
fn preview_converts_limited_range_and_rejects_truncation() {
    let mut src = Nv12Frame::new(
        4,
        2,
        0,
        42,
        vec![16, 235, 81, 81, 16, 235, 81, 81, 128, 128, 90, 240],
    )
    .unwrap();
    let mut out = RgbaFrame {
        width: 0,
        height: 0,
        sequence: 0,
        data: vec![],
    };
    nv12_to_rgba(&src, &mut out).unwrap();
    assert_eq!(out.sequence, 42);
    assert_eq!(
        out.data,
        [
            0, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255
        ]
        .repeat(2)
    );
    src.data.pop();
    assert!(nv12_to_rgba(&src, &mut out).is_err());
    assert!(
        Nv12Processor::new()
            .process(
                &src,
                Resolution::new(4, 2),
                TransformConfig::default(),
                &mut fixture()
            )
            .is_err()
    );
}
