//! Pixel-level redaction filters: origin-aligned mosaic and edge-clamped separable Gaussian blur.

use minishot_core::{RectI, RgbaImage};

/// Generates a mosaic patch covering `pixel_rect` (clamped to `source`).
/// Block cells are aligned to image origin `(0, 0)` so moving a redaction does not shift mosaic blocks.
pub fn apply_mosaic_patch(
    source: &RgbaImage,
    pixel_rect: RectI,
    block_px: f32,
) -> Option<RgbaImage> {
    let src_w = source.width() as i32;
    let src_h = source.height() as i32;
    let img_bounds = RectI::new(0, 0, src_w, src_h);
    let clamped = pixel_rect.intersect(img_bounds)?;

    let out_w = clamped.width as u32;
    let out_h = clamped.height as u32;
    let block = (block_px.round() as i32).max(1);

    let src_data = source.data();
    let src_stride = source.width() as usize;
    let out_stride = out_w as usize;
    let mut out = vec![0u8; out_stride * (out_h as usize) * 4];

    let start_bx = clamped.x.div_euclid(block) * block;
    let start_by = clamped.y.div_euclid(block) * block;

    let mut cell_y = start_by;
    while cell_y < clamped.bottom() {
        let sy0 = cell_y.max(0);
        let sy1 = (cell_y + block).min(src_h);
        let dy0 = cell_y.max(clamped.y);
        let dy1 = (cell_y + block).min(clamped.bottom());

        let mut cell_x = start_bx;
        while cell_x < clamped.right() {
            let sx0 = cell_x.max(0);
            let sx1 = (cell_x + block).min(src_w);

            // Average across the full origin-aligned block (clamped to source image bounds),
            // so moving `pixel_rect` never changes the color of any mosaic cell.
            let mut sum_r = 0u64;
            let mut sum_g = 0u64;
            let mut sum_b = 0u64;
            let mut sum_a = 0u64;
            let count = ((sx1 - sx0) as u64) * ((sy1 - sy0) as u64);

            for sy in sy0..sy1 {
                let row_off = (sy as usize) * src_stride;
                for sx in sx0..sx1 {
                    let idx = (row_off + (sx as usize)) * 4;
                    sum_r += src_data[idx] as u64;
                    sum_g += src_data[idx + 1] as u64;
                    sum_b += src_data[idx + 2] as u64;
                    sum_a += src_data[idx + 3] as u64;
                }
            }

            let half = count / 2;
            let avg = [
                ((sum_r + half) / count) as u8,
                ((sum_g + half) / count) as u8,
                ((sum_b + half) / count) as u8,
                ((sum_a + half) / count) as u8,
            ];

            let dx0 = cell_x.max(clamped.x);
            let dx1 = (cell_x + block).min(clamped.right());
            for y in dy0..dy1 {
                let dst_row = ((y - clamped.y) as usize) * out_stride;
                for x in dx0..dx1 {
                    let dst_idx = (dst_row + ((x - clamped.x) as usize)) * 4;
                    out[dst_idx..dst_idx + 4].copy_from_slice(&avg);
                }
            }

            cell_x += block;
        }
        cell_y += block;
    }

    RgbaImage::new(out_w, out_h, out).ok()
}

/// Generates a Gaussian-blurred patch covering `pixel_rect` (clamped to `source`).
/// Samples a padded neighborhood with clamped edge pixels so borders do not darken.
pub fn apply_blur_patch(
    source: &RgbaImage,
    pixel_rect: RectI,
    radius_px: f32,
) -> Option<RgbaImage> {
    let src_w = source.width() as i32;
    let src_h = source.height() as i32;
    let img_bounds = RectI::new(0, 0, src_w, src_h);
    let clamped = pixel_rect.intersect(img_bounds)?;

    let out_w = clamped.width as usize;
    let out_h = clamped.height as usize;
    let src_data = source.data();
    let src_stride = source.width() as usize;

    // Zero or negligible blur radius: return direct crop.
    if !radius_px.is_finite() || radius_px <= 0.1 {
        let mut out = vec![0u8; out_w * out_h * 4];
        for oy in 0..out_h {
            let sy = (clamped.y as usize) + oy;
            let src_start = (sy * src_stride + (clamped.x as usize)) * 4;
            let dst_start = oy * out_w * 4;
            out[dst_start..dst_start + out_w * 4]
                .copy_from_slice(&src_data[src_start..src_start + out_w * 4]);
        }
        return RgbaImage::new(out_w as u32, out_h as u32, out).ok();
    }

    let sigma = radius_px;
    let kernel_radius = (sigma * 3.0).ceil().clamp(1.0, 128.0) as i32;
    let kernel_len = (kernel_radius * 2 + 1) as usize;
    let mut kernel = Vec::with_capacity(kernel_len);
    let inv_two_sigma_sq = 1.0 / (2.0 * sigma * sigma);
    let mut weight_sum = 0.0_f32;
    for k in -kernel_radius..=kernel_radius {
        let kf = k as f32;
        let w = (-(kf * kf) * inv_two_sigma_sq).exp();
        kernel.push(w);
        weight_sum += w;
    }
    for w in &mut kernel {
        *w /= weight_sum;
    }

    // Pass 1 (horizontal): blur every source row needed by the vertical pass,
    // clamping out-of-bounds x coordinates to `[0, src_w - 1]`.
    let hy0 = (clamped.y - kernel_radius).max(0);
    let hy1 = (clamped.bottom() + kernel_radius).min(src_h);
    let temp_h = (hy1 - hy0) as usize;
    let mut temp = vec![[0.0_f32; 4]; out_w * temp_h];

    let max_x = src_w - 1;
    for ty in 0..temp_h {
        let sy = (hy0 + ty as i32) as usize;
        let src_row = sy * src_stride;
        let temp_row = ty * out_w;

        for ox in 0..out_w {
            let cx = clamped.x + ox as i32;
            let mut acc = [0.0_f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sx = (cx + ki as i32 - kernel_radius).clamp(0, max_x) as usize;
                let idx = (src_row + sx) * 4;
                let a = src_data[idx + 3] as f32 / 255.0;
                acc[0] += (src_data[idx] as f32) * a * w;
                acc[1] += (src_data[idx + 1] as f32) * a * w;
                acc[2] += (src_data[idx + 2] as f32) * a * w;
                acc[3] += a * w;
            }
            temp[temp_row + ox] = acc;
        }
    }

    // Pass 2 (vertical): blur across rows in `temp`, clamping out-of-bounds y to `[0, src_h - 1]`.
    let mut out = vec![0u8; out_w * out_h * 4];
    let max_y = src_h - 1;
    for oy in 0..out_h {
        let cy = clamped.y + oy as i32;
        let dst_row = oy * out_w;

        for ox in 0..out_w {
            let mut acc = [0.0_f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sy = (cy + ki as i32 - kernel_radius).clamp(0, max_y);
                let ty = (sy - hy0) as usize;
                let p = temp[ty * out_w + ox];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }

            let dst_idx = (dst_row + ox) * 4;
            let a = acc[3].clamp(0.0, 1.0);
            if a > 1e-6 {
                out[dst_idx] = (acc[0] / a).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + 1] = (acc[1] / a).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + 2] = (acc[2] / a).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    RgbaImage::new(out_w as u32, out_h as u32, out).ok()
}
