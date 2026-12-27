use cambridge_core::{
    CamBridgeError, Nv12Frame, Resolution, Result, RgbaFrame, Rotation, ScaleMode, TransformConfig,
    preview_dimensions,
};

pub(crate) fn frame_len(res: Resolution) -> Result<usize> {
    if !res.is_valid_nv12() || res.y_plane_len() > isize::MAX as usize / 4 {
        return Err(CamBridgeError::InvalidConfig(format!(
            "invalid frame size {res:?}"
        )));
    }
    Ok(res.nv12_byte_len())
}

fn validate(src: &Nv12Frame) -> Result<Resolution> {
    let res = Resolution::new(src.width, src.height);
    if src.data.len() != frame_len(res)? {
        return Err(CamBridgeError::InvalidConfig(
            "incorrect NV12 buffer length".into(),
        ));
    }
    Ok(res)
}

#[derive(Clone, Copy)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    fn full(res: Resolution) -> Self {
        Self {
            x: 0,
            y: 0,
            w: res.width as usize,
            h: res.height as usize,
        }
    }

    // Fit the given aspect inside this rectangle. Round to the nearest even
    // size and bias a one-pixel centering tie toward the top or left.
    fn fit(mut self, aspect: Self) -> Self {
        let even = |num: usize, den: usize| (num / den + 1).max(2) & !1;
        if self.w * aspect.h > self.h * aspect.w {
            let w = even(self.h * aspect.w, aspect.h);
            self.x = ((self.w - w) / 2) & !1;
            self.w = w;
        } else {
            let h = even(self.w * aspect.h, aspect.w);
            self.y = ((self.h - h) / 2) & !1;
            self.h = h;
        }
        self
    }

    fn chroma(self) -> Self {
        Self {
            x: self.x / 2,
            y: self.y / 2,
            w: self.w / 2,
            h: self.h / 2,
        }
    }
}

/// Nearest-neighbor scaling with reusable per-axis source index tables.
#[derive(Default)]
pub struct Nv12Processor {
    columns: Vec<usize>,
    rows: Vec<usize>,
}

impl Nv12Processor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rotate clockwise, then mirror horizontally in the displayed orientation.
    /// The destination is resized as needed and retains the source timing.
    pub fn process(
        &mut self,
        src: &Nv12Frame,
        target: Resolution,
        transform: TransformConfig,
        dst: &mut Nv12Frame,
    ) -> Result<()> {
        let source = validate(src)?;
        let len = frame_len(target)?;
        dst.data.resize(len, 0);
        dst.width = target.width;
        dst.height = target.height;
        dst.sequence = src.sequence;
        dst.timestamp_ns = src.timestamp_ns;
        if source == target && transform.is_identity() {
            dst.data.copy_from_slice(&src.data);
            return Ok(());
        }
        if source == target && !transform.mirror_horizontal && transform.rotation == Rotation::Deg0
        {
            dst.data.copy_from_slice(&src.data);
            let (y, _) = dst.planes_mut();
            apply_luma_tone(y, transform.exposure_ev, transform.contrast);
            return Ok(());
        }

        let rotated = match transform.rotation {
            Rotation::Deg90 | Rotation::Deg270 => Resolution::new(source.height, source.width),
            _ => source,
        };
        let mut input = Rect::full(rotated);
        let mut output = Rect::full(target);
        let (y, uv) = dst.planes_mut();
        match transform.scale_mode {
            ScaleMode::Fit => {
                output = output.fit(input);
                if output.w != target.width as usize || output.h != target.height as usize {
                    y.fill(16);
                    uv.fill(128);
                }
            }
            ScaleMode::Fill => input = input.fit(output),
            ScaleMode::Stretch => {}
        }
        self.scale(
            src.y_plane(),
            input,
            y,
            output,
            (source.width as usize, target.width as usize),
            transform,
        );
        self.scale(
            src.uv_plane().as_chunks::<2>().0,
            input.chroma(),
            uv.as_chunks_mut::<2>().0,
            output.chroma(),
            (source.width as usize / 2, target.width as usize / 2),
            transform,
        );
        if transform.has_tone_adjustment() {
            apply_luma_tone(y, transform.exposure_ev, transform.contrast);
        }
        Ok(())
    }

    fn scale<T: Copy>(
        &mut self,
        src: &[T],
        input: Rect,
        dst: &mut [T],
        output: Rect,
        (source_width, stride): (usize, usize),
        transform: TransformConfig,
    ) {
        // Each coordinate contributes independently to a linear source index.
        // For 90 and 270 degrees the displayed X axis advances by a source row.
        let (transpose, flip_x, flip_y) = match transform.rotation {
            Rotation::Deg0 => (false, false, false),
            Rotation::Deg90 => (true, true, false),
            Rotation::Deg180 => (false, true, true),
            Rotation::Deg270 => (true, false, true),
        };
        // input can be cropped, so recover the full source dimensions before
        // choosing strides and reversing coordinates.
        let (full_w, full_h) = if transpose {
            (src.len() / source_width, source_width)
        } else {
            (source_width, src.len() / source_width)
        };
        self.columns.clear();
        self.rows.clear();
        self.columns.extend((0..output.w).map(|x| {
            let x = if transform.mirror_horizontal {
                output.w - 1 - x
            } else {
                x
            };
            let x = input.x + sample(x, input.w, output.w);
            let x = if flip_x { full_w - 1 - x } else { x };
            if transpose { x * full_h } else { x }
        }));
        self.rows.extend((0..output.h).map(|y| {
            let y = input.y + sample(y, input.h, output.h);
            let y = if flip_y { full_h - 1 - y } else { y };
            if transpose { y } else { y * full_w }
        }));

        for (row, &base) in dst.chunks_exact_mut(stride).skip(output.y).zip(&self.rows) {
            for (pixel, &offset) in row[output.x..].iter_mut().zip(&self.columns) {
                *pixel = src[base + offset];
            }
        }
    }
}

fn sample(i: usize, from: usize, to: usize) -> usize {
    // Both dimensions are u32 and i < to, so this fits usize on Windows x64.
    (i * from + from / 2) / to
}

/// Apply real-time software exposure (EV) and contrast adjustment to limited-range NV12 Y-plane via 256B LUT.
pub fn apply_luma_tone(y_plane: &mut [u8], exposure_ev: f32, contrast: f32) {
    let ev = exposure_ev.clamp(-2.0, 2.0);
    let ct = contrast.clamp(0.5, 2.0);
    let gain = 2.0f32.powf(ev * 0.5);
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        // Normalize limited-range luma [16, 235] -> [0.0, 1.0], apply exposure gain & contrast around midpoint.
        let norm = ((i as f32) - 16.0) / 219.0;
        let exposed = (norm.max(0.0) * gain).clamp(0.0, 1.5);
        let contrasted = ((exposed - 0.5) * ct + 0.5).clamp(0.0, 1.0);
        *slot = (16.0 + contrasted * 219.0).round().clamp(16.0, 235.0) as u8;
    }
    for px in y_plane.iter_mut() {
        *px = lut[*px as usize];
    }
}

#[inline]
fn bt601_to_rgba(y: u8, u: i32, v: i32) -> [u8; 4] {
    let c = 298 * (y as i32 - 16) + 128;
    let channel = |delta: i32| ((c + delta) >> 8).clamp(0, 255) as u8;
    [
        channel(409 * v),
        channel(-100 * u - 208 * v),
        channel(516 * u),
        255,
    ]
}

/// Convert limited-range BT.601 NV12 to opaque RGBA8 in a reusable buffer.
pub fn nv12_to_rgba(frame: &Nv12Frame, out: &mut RgbaFrame) -> Result<()> {
    let res = validate(frame)?;
    out.width = res.width;
    out.height = res.height;
    out.sequence = frame.sequence;
    out.data.resize(res.y_plane_len() * 4, 0);
    let width = res.width as usize;
    for (row, (luma, rgba)) in frame
        .y_plane()
        .chunks_exact(width)
        .zip(out.data.chunks_exact_mut(width * 4))
        .enumerate()
    {
        let start = row / 2 * width;
        let uv = &frame.uv_plane()[start..start + width];
        for ((ys, pair), pixels) in luma
            .as_chunks::<2>()
            .0
            .iter()
            .zip(uv.as_chunks::<2>().0)
            .zip(rgba.as_chunks_mut::<8>().0)
        {
            let u = pair[0] as i32 - 128;
            let v = pair[1] as i32 - 128;
            for (&y, pixel) in ys.iter().zip(pixels.as_chunks_mut::<4>().0) {
                pixel.copy_from_slice(&bt601_to_rgba(y, u, v));
            }
        }
    }
    Ok(())
}

/// Convert and downscale limited-range BT.601 NV12 directly to opaque RGBA8 in a single pass.
pub fn nv12_to_rgba_downscaled(
    frame: &Nv12Frame,
    max_width: u32,
    max_height: u32,
    out: &mut RgbaFrame,
) -> Result<()> {
    let source = validate(frame)?;
    let target = preview_dimensions(source, max_width, max_height);
    if target == source {
        return nv12_to_rgba(frame, out);
    }

    let src_w = source.width as usize;
    let src_h = source.height as usize;
    let dst_w = target.width as usize;
    let dst_h = target.height as usize;
    let y_plane = frame.y_plane();
    let uv_plane = frame.uv_plane();

    out.width = target.width;
    out.height = target.height;
    out.sequence = frame.sequence;
    out.data.resize(dst_w * dst_h * 4, 0);

    for (dst_y, rgba_row) in out.data.chunks_exact_mut(dst_w * 4).enumerate() {
        let src_y = sample(dst_y, src_h, dst_h).min(src_h - 1);
        let y_row = &y_plane[src_y * src_w..(src_y + 1) * src_w];
        let uv_start = (src_y / 2) * src_w;
        let uv_row = &uv_plane[uv_start..uv_start + src_w];
        for (dst_x, pixel) in rgba_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let src_x = sample(dst_x, src_w, dst_w).min(src_w - 1);
            let uv_idx = (src_x / 2) * 2;
            let u = uv_row[uv_idx] as i32 - 128;
            let v = uv_row[uv_idx + 1] as i32 - 128;
            pixel.copy_from_slice(&bt601_to_rgba(y_row[src_x], u, v));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
