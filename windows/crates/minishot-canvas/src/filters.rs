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

    // Small sigma: exact separable Gaussian (kernel <= 11 taps) is already tiny and maximally smooth.
    let sigma = radius_px;
    if sigma < 1.5 {
        return apply_small_gaussian_blur(source, clamped, sigma);
    }

    // Large sigma: 3-pass separable sliding-window box blur (Kovesi / W3C Gaussian approximation).
    // O(1) work per pixel independent of blur radius, edge-clamped so borders never darken.
    let radii = gaussian_box_radii(sigma);
    let pad = radii[0] + radii[1] + radii[2];
    let pw = out_w + (pad as usize) * 2;
    let ph = out_h + (pad as usize) * 2;

    let max_x = src_w - 1;
    let max_y = src_h - 1;
    let mut buf_a = vec![[0.0_f32; 4]; pw * ph];
    let mut buf_b = vec![[0.0_f32; 4]; pw * ph];

    // Seed padded premultiplied f32 buffer with edge-clamped source pixels.
    for py in 0..ph {
        let sy = (clamped.y + py as i32 - pad).clamp(0, max_y) as usize;
        let src_row = sy * src_stride;
        let dst_row = py * pw;
        for px in 0..pw {
            let sx = (clamped.x + px as i32 - pad).clamp(0, max_x) as usize;
            let idx = (src_row + sx) * 4;
            let a = src_data[idx + 3] as f32 * (1.0 / 255.0);
            buf_a[dst_row + px] = [
                src_data[idx] as f32 * a,
                src_data[idx + 1] as f32 * a,
                src_data[idx + 2] as f32 * a,
                a,
            ];
        }
    }

    for r in radii {
        if r <= 0 {
            continue;
        }
        box_blur_horiz(&buf_a, &mut buf_b, pw, ph, r as usize);
        box_blur_vert(&buf_b, &mut buf_a, pw, ph, r as usize);
    }

    let mut out = vec![0u8; out_w * out_h * 4];
    let pad_u = pad as usize;
    for oy in 0..out_h {
        let src_row = (oy + pad_u) * pw + pad_u;
        let dst_row = oy * out_w;
        for ox in 0..out_w {
            let p = buf_a[src_row + ox];
            let dst_idx = (dst_row + ox) * 4;
            let a = p[3].clamp(0.0, 1.0);
            if a > 1e-6 {
                out[dst_idx] = (p[0] / a).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + 1] = (p[1] / a).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + 2] = (p[2] / a).round().clamp(0.0, 255.0) as u8;
                out[dst_idx + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    RgbaImage::new(out_w as u32, out_h as u32, out).ok()
}

/// Computes integer half-widths (`r`) for 3 box-blur passes approximating Gaussian `sigma`.
fn gaussian_box_radii(sigma: f32) -> [i32; 3] {
    let clamped_sigma = sigma.min(64.0);
    let w_ideal = ((12.0 * clamped_sigma * clamped_sigma / 3.0) + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    wl = wl.max(1);
    let wu = wl + 2;
    let m_ideal =
        (12.0 * clamped_sigma * clamped_sigma - 3.0 * (wl * wl) as f32 - 12.0 * wl as f32 - 9.0)
            / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round().clamp(0.0, 3.0) as usize;
    let mut radii = [0i32; 3];
    for (i, slot) in radii.iter_mut().enumerate() {
        let w = if i < m { wl } else { wu };
        *slot = ((w - 1) / 2).clamp(1, 128);
    }
    radii
}

fn box_blur_horiz(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, r: usize) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let max_x = w - 1;
    for y in 0..h {
        let row = y * w;
        let first = src[row];
        let mut acc = [
            first[0] * (r + 1) as f32,
            first[1] * (r + 1) as f32,
            first[2] * (r + 1) as f32,
            first[3] * (r + 1) as f32,
        ];
        for i in 1..=r {
            let p = src[row + i.min(max_x)];
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
            acc[3] += p[3];
        }
        for x in 0..w {
            dst[row + x] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
            let sub_x = x.saturating_sub(r);
            let add_x = (x + r + 1).min(max_x);
            let sub_p = src[row + sub_x];
            let add_p = src[row + add_x];
            acc[0] += add_p[0] - sub_p[0];
            acc[1] += add_p[1] - sub_p[1];
            acc[2] += add_p[2] - sub_p[2];
            acc[3] += add_p[3] - sub_p[3];
        }
    }
}

fn box_blur_vert(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, r: usize) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let max_y = h - 1;
    let mut acc = vec![[0.0_f32; 4]; w];

    // Initialize sliding column accumulators for y = 0.
    for x in 0..w {
        let first = src[x];
        acc[x] = [
            first[0] * (r + 1) as f32,
            first[1] * (r + 1) as f32,
            first[2] * (r + 1) as f32,
            first[3] * (r + 1) as f32,
        ];
    }
    for i in 1..=r {
        let row = i.min(max_y) * w;
        for x in 0..w {
            let p = src[row + x];
            acc[x][0] += p[0];
            acc[x][1] += p[1];
            acc[x][2] += p[2];
            acc[x][3] += p[3];
        }
    }

    for y in 0..h {
        let dst_row = y * w;
        let sub_row = y.saturating_sub(r) * w;
        let add_row = (y + r + 1).min(max_y) * w;
        for x in 0..w {
            let a = &mut acc[x];
            dst[dst_row + x] = [a[0] * inv, a[1] * inv, a[2] * inv, a[3] * inv];
            let sub_p = src[sub_row + x];
            let add_p = src[add_row + x];
            a[0] += add_p[0] - sub_p[0];
            a[1] += add_p[1] - sub_p[1];
            a[2] += add_p[2] - sub_p[2];
            a[3] += add_p[3] - sub_p[3];
        }
    }
}

fn apply_small_gaussian_blur(source: &RgbaImage, clamped: RectI, sigma: f32) -> Option<RgbaImage> {
    let src_w = source.width() as i32;
    let src_h = source.height() as i32;
    let out_w = clamped.width as usize;
    let out_h = clamped.height as usize;
    let src_data = source.data();
    let src_stride = source.width() as usize;

    let kernel_radius = (sigma * 3.0).ceil().clamp(1.0, 8.0) as i32;
    let mut kernel = Vec::with_capacity((kernel_radius * 2 + 1) as usize);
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
                let a = src_data[idx + 3] as f32 * (1.0 / 255.0);
                acc[0] += (src_data[idx] as f32) * a * w;
                acc[1] += (src_data[idx + 1] as f32) * a * w;
                acc[2] += (src_data[idx + 2] as f32) * a * w;
                acc[3] += a * w;
            }
            temp[temp_row + ox] = acc;
        }
    }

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
