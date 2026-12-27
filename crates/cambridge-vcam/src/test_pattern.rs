use crate::nv12::frame_len;
use cambridge_core::{Nv12Frame, Resolution, Result};
use std::{fmt::Write, time::Duration};

// Limited-range BT.601 white, yellow, cyan, green, magenta, red, blue, black.
const BARS: [[u8; 3]; 8] = [
    [235, 128, 128],
    [210, 16, 146],
    [170, 166, 16],
    [145, 54, 34],
    [106, 202, 222],
    [81, 90, 240],
    [41, 240, 110],
    [16, 128, 128],
];

pub struct TestPatternGenerator {
    size: Resolution,
    label: String,
}

impl TestPatternGenerator {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            size: Resolution::new(width, height),
            label: String::with_capacity(80),
        }
    }

    pub fn render(
        &mut self,
        frame_index: u64,
        elapsed: Duration,
        dst: &mut Nv12Frame,
    ) -> Result<()> {
        dst.data.resize(frame_len(self.size)?, 0);
        dst.width = self.size.width;
        dst.height = self.size.height;
        dst.sequence = frame_index;
        dst.timestamp_ns = elapsed.as_nanos().min(u64::MAX as u128) as u64;
        let (w, h) = (dst.width as usize, dst.height as usize);
        let (y, uv) = dst.planes_mut();

        // Build a single row in each plane and replicate it at memory speed.
        let phase = (elapsed.as_millis() % 32000) as usize * w / 32000;
        for x in (0..w).step_by(2) {
            let [l, u, v] = BARS[((x + phase) % w) * BARS.len() / w];
            y[x..x + 2].fill(l);
            uv[x..x + 2].copy_from_slice(&[u, v]);
        }
        repeat_row(y, w);
        repeat_row(uv, w);

        self.label.clear();
        let s = elapsed.as_secs();
        write!(
            self.label,
            "CAMBRIDGE POC  FRAME: {frame_index}  TIME: {:02}:{:02}:{:02}.{:03}",
            s / 3600,
            s / 60 % 60,
            s % 60,
            elapsed.subsec_millis()
        )
        .unwrap();
        // Reserve space for at least eight counter digits to avoid zooming as
        // the counter grows. Clip the label safely on very small test frames.
        let scale = (w / (6 * self.label.len().max(54))).min(h / 16).max(1);
        let banner = (11 * scale).next_multiple_of(2).min(h);
        let side = (w.min(h) / 9).max(2) & !1;
        let bounce = |limit: usize, period: u128| {
            let t = elapsed.as_millis() % (2 * period);
            ((period - t.abs_diff(period)) * (limit - side) as u128 / period) as usize & !1
        };
        let margin = banner.min(h - side);
        let (x, top) = (bounce(w, 4100), margin + bounce(h - margin, 2700));
        for row in uv.chunks_exact_mut(w).skip(top / 2).take(side / 2) {
            row[x..x + side].fill(128);
        }
        let edge = (side / 20).max(1);
        for (i, row) in y.chunks_exact_mut(w).skip(top).take(side).enumerate() {
            row[x..x + side].fill(16);
            if (edge..side - edge).contains(&i) {
                row[x + edge..x + side - edge].fill(235);
            }
        }

        y[..banner * w].fill(16);
        uv[..banner / 2 * w].fill(128);
        for (i, c) in self.label.bytes().enumerate() {
            let left = (2 + 6 * i) * scale;
            if left + 5 * scale > w {
                break;
            }
            for (line, bits) in glyph(c).into_iter().enumerate() {
                let top = (2 + line) * scale;
                for row in y.chunks_exact_mut(w).skip(top).take(scale) {
                    for col in 0..5 {
                        if bits & (16 >> col) != 0 {
                            let x = left + col * scale;
                            row[x..x + scale].fill(235);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn repeat_row(plane: &mut [u8], width: usize) {
    let (first, rest) = plane.split_at_mut(width);
    for row in rest.chunks_exact_mut(width) {
        row.copy_from_slice(first);
    }
}

// Each row is five bits, most significant pixel on the left.
fn glyph(c: u8) -> [u8; 7] {
    match c {
        b'A' => [14, 17, 17, 31, 17, 17, 17],
        b'B' => [30, 17, 17, 30, 17, 17, 30],
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'D' => [30, 17, 17, 17, 17, 17, 30],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'F' => [31, 16, 16, 30, 16, 16, 16],
        b'G' => [14, 17, 16, 23, 17, 17, 14],
        b'I' => [31, 4, 4, 4, 4, 4, 31],
        b'M' => [17, 27, 21, 21, 17, 17, 17],
        b'O' => [14, 17, 17, 17, 17, 17, 14],
        b'P' => [30, 17, 17, 30, 16, 16, 16],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'T' => [31, 4, 4, 4, 4, 4, 4],
        b'0' => [14, 17, 19, 21, 25, 17, 14],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        b'2' => [14, 17, 1, 2, 4, 8, 31],
        b'3' => [30, 1, 1, 14, 1, 1, 30],
        b'4' => [2, 6, 10, 18, 31, 2, 2],
        b'5' => [31, 16, 16, 30, 1, 1, 30],
        b'6' => [14, 16, 16, 30, 17, 17, 14],
        b'7' => [31, 1, 2, 4, 8, 8, 8],
        b'8' => [14, 17, 17, 14, 17, 17, 14],
        b'9' => [14, 17, 17, 15, 1, 1, 14],
        b':' => [0, 4, 4, 0, 4, 4, 0],
        b'.' => [0, 0, 0, 0, 0, 6, 6],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_time_and_bars_animate_independently() {
        let mut pattern = TestPatternGenerator::new(640, 360);
        let mut frame = Nv12Frame::new_zeroed(2, 2, 0, 0).unwrap();
        pattern.render(1, Duration::ZERO, &mut frame).unwrap();
        let first = frame.clone();
        pattern.render(2, Duration::ZERO, &mut frame).unwrap();
        assert_ne!(first.y_plane(), frame.y_plane());
        assert_eq!(first.uv_plane(), frame.uv_plane());
        pattern
            .render(2, Duration::from_millis(3_723_045), &mut frame)
            .unwrap();
        assert_eq!(pattern.label, "CAMBRIDGE POC  FRAME: 2  TIME: 01:02:03.045");
        assert_ne!(first.uv_plane(), frame.uv_plane());
        assert_eq!(frame.timestamp_ns, 3_723_045_000_000);
        assert!(frame.uv_plane()[..640 * 6].iter().all(|&v| v == 128));
    }
}
