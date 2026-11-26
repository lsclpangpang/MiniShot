//! Top-left-origin 2D geometry primitives and unpremultiplied RGBA8 image buffer.

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ImageError {
    #[error("image dimensions must be non-zero (got {width}x{height})")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("pixel buffer length {actual} does not match expected {expected}")]
    BufferSizeMismatch { expected: usize, actual: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

impl PointI {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn offset(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
        }
    }

    pub fn distance_to(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SizeU {
    pub width: u32,
    pub height: u32,
}

impl SizeU {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SizeF {
    pub width: f32,
    pub height: f32,
}

impl SizeF {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// Integer rectangle in physical pixel coordinates (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub const fn contains_point(self, p: PointI) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            None
        } else {
            Some(Self::from_ltrb(left, top, right, bottom))
        }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self::from_ltrb(left, top, right, bottom)
    }

    pub const fn offset(self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width,
            height: self.height,
        }
    }

    pub const fn inset(self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width - dx * 2,
            height: self.height - dy * 2,
        }
    }
}

/// Floating-point rectangle in logical DIP coordinates (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_points(a: PointF, b: PointF) -> Self {
        Self {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            width: (a.x - b.x).abs(),
            height: (a.y - b.y).abs(),
        }
    }

    pub const fn min_x(self) -> f32 {
        self.x
    }

    pub const fn min_y(self) -> f32 {
        self.y
    }

    pub fn max_x(self) -> f32 {
        self.x + self.width
    }

    pub fn max_y(self) -> f32 {
        self.y + self.height
    }

    pub fn mid_x(self) -> f32 {
        self.x + self.width * 0.5
    }

    pub fn mid_y(self) -> f32 {
        self.y + self.height * 0.5
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn contains(self, p: PointF) -> bool {
        p.x >= self.x && p.x <= self.max_x() && p.y >= self.y && p.y <= self.max_y()
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.max_x().min(other.max_x());
        let bottom = self.max_y().min(other.max_y());
        if right <= left || bottom <= top {
            None
        } else {
            Some(Self::new(left, top, right - left, bottom - top))
        }
    }

    pub fn intersects(self, other: Self) -> bool {
        self.intersect(other).is_some()
    }

    pub fn offset(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    pub fn inset(self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            self.width - dx * 2.0,
            self.height - dy * 2.0,
        )
    }

    pub fn rounded(self) -> Self {
        Self::new(
            self.x.round(),
            self.y.round(),
            self.width.round(),
            self.height.round(),
        )
    }

    pub fn integral(self) -> RectI {
        let left = self.x.floor() as i32;
        let top = self.y.floor() as i32;
        let right = self.max_x().ceil() as i32;
        let bottom = self.max_y().ceil() as i32;
        RectI::from_ltrb(left, top, right, bottom)
    }

    /// Four corners in clockwise order starting at top-left: TL, TR, BR, BL.
    pub fn corners(self) -> [PointF; 4] {
        [
            PointF::new(self.min_x(), self.min_y()),
            PointF::new(self.max_x(), self.min_y()),
            PointF::new(self.max_x(), self.max_y()),
            PointF::new(self.min_x(), self.max_y()),
        ]
    }
}

/// Straight (unpremultiplied) 8-bit sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, alpha: f32) -> Self {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self { a, ..self }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Matches macOS `CounterAnnotation` contrast rule:
    /// `brightness > 0.85 && saturation < 0.3` in HSB/HSV.
    pub fn is_light(self) -> bool {
        let rf = self.r as f32 / 255.0;
        let gf = self.g as f32 / 255.0;
        let bf = self.b as f32 / 255.0;
        let max = rf.max(gf).max(bf);
        let min = rf.min(gf).min(bf);
        let sat = if max == 0.0 { 0.0 } else { (max - min) / max };
        max > 0.85 && sat < 0.3
    }
}

/// Top-left-origin, row-major, unpremultiplied RGBA8 image buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, ImageError> {
        let expected = checked_rgba_len(width, height)?;
        if data.len() != expected {
            return Err(ImageError::BufferSizeMismatch {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn solid(width: u32, height: u32, color: RgbaColor) -> Self {
        let count = (width as usize).saturating_mul(height as usize);
        let mut data = Vec::with_capacity(count.saturating_mul(4));
        for _ in 0..count {
            data.extend_from_slice(&[color.r, color.g, color.b, color.a]);
        }
        Self {
            width,
            height,
            data,
        }
    }

    /// Converts a top-down Win32 BGRA8 buffer into an RGBA8 `RgbaImage`.
    pub fn from_bgra_top_down(width: u32, height: u32, bgra: &[u8]) -> Result<Self, ImageError> {
        let expected = checked_rgba_len(width, height)?;
        if bgra.len() != expected {
            return Err(ImageError::BufferSizeMismatch {
                expected,
                actual: bgra.len(),
            });
        }
        let mut data = vec![0u8; expected];
        for (dst, src) in data
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(bgra.as_chunks::<4>().0)
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Converts this RGBA8 image into a top-down Win32 BGRA8 buffer.
    pub fn to_bgra_top_down(&self) -> Vec<u8> {
        let mut bgra = vec![0u8; self.data.len()];
        for (dst, src) in bgra
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.data.as_chunks::<4>().0)
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        bgra
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn size(&self) -> SizeU {
        SizeU::new(self.width, self.height)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    pub fn pixel(&self, x: u32, y: u32) -> Option<RgbaColor> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        Some(RgbaColor::rgba(
            self.data[idx],
            self.data[idx + 1],
            self.data[idx + 2],
            self.data[idx + 3],
        ))
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, color: RgbaColor) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        self.data[idx] = color.r;
        self.data[idx + 1] = color.g;
        self.data[idx + 2] = color.b;
        self.data[idx + 3] = color.a;
    }

    /// Crops `rect` (clamped to image bounds). Returns `None` if intersection is empty.
    pub fn crop(&self, rect: RectI) -> Option<RgbaImage> {
        if self.width == 0 || self.height == 0 || rect.is_empty() {
            return None;
        }
        let img_w = i64::from(self.width);
        let img_h = i64::from(self.height);
        let x0 = i64::from(rect.x).clamp(0, img_w);
        let y0 = i64::from(rect.y).clamp(0, img_h);
        let x1 = (i64::from(rect.x) + i64::from(rect.width)).clamp(0, img_w);
        let y1 = (i64::from(rect.y) + i64::from(rect.height)).clamp(0, img_h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }

        let crop_w = (x1 - x0) as u32;
        let crop_h = (y1 - y0) as u32;
        let row_bytes = (crop_w as usize).checked_mul(4)?;
        let total_bytes = row_bytes.checked_mul(crop_h as usize)?;
        let src_stride = (self.width as usize) * 4;
        let x0_bytes = (x0 as usize) * 4;

        let mut out = vec![0u8; total_bytes];
        for row in 0..(crop_h as usize) {
            let src_start = ((y0 as usize) + row) * src_stride + x0_bytes;
            let dst_start = row * row_bytes;
            out[dst_start..dst_start + row_bytes]
                .copy_from_slice(&self.data[src_start..src_start + row_bytes]);
        }
        Some(RgbaImage {
            width: crop_w,
            height: crop_h,
            data: out,
        })
    }

    /// Resizes using bilinear interpolation (used for thumbnails and horizontal downsampling).
    pub fn resize_bilinear(&self, dst_w: u32, dst_h: u32) -> Option<RgbaImage> {
        if self.width == 0 || self.height == 0 || dst_w == 0 || dst_h == 0 {
            return None;
        }
        if dst_w == self.width && dst_h == self.height {
            return Some(self.clone());
        }

        let out_len = checked_rgba_len(dst_w, dst_h).ok()?;
        let src_w = self.width as usize;
        let src_h = self.height as usize;
        let dw = dst_w as usize;
        let dh = dst_h as usize;

        let x_samples: Vec<(usize, usize, f32)> = (0..dw)
            .map(|x| {
                let sx = (((x as f64 + 0.5) * src_w as f64) / dw as f64 - 0.5)
                    .clamp(0.0, (src_w - 1) as f64);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(src_w - 1);
                (x0, x1, (sx - x0 as f64) as f32)
            })
            .collect();

        let mut out = vec![0u8; out_len];
        let src_stride = src_w * 4;

        for y in 0..dh {
            let sy = (((y as f64 + 0.5) * src_h as f64) / dh as f64 - 0.5)
                .clamp(0.0, (src_h - 1) as f64);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(src_h - 1);
            let fy = (sy - y0 as f64) as f32;

            let row0 = &self.data[y0 * src_stride..(y0 + 1) * src_stride];
            let row1 = &self.data[y1 * src_stride..(y1 + 1) * src_stride];
            let dst_row = &mut out[y * dw * 4..(y + 1) * dw * 4];

            for (x, &(x0, x1, fx)) in x_samples.iter().enumerate() {
                let p00 = &row0[x0 * 4..x0 * 4 + 4];
                let p10 = &row0[x1 * 4..x1 * 4 + 4];
                let p01 = &row1[x0 * 4..x0 * 4 + 4];
                let p11 = &row1[x1 * 4..x1 * 4 + 4];

                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let dst_px = &mut dst_row[x * 4..x * 4 + 4];
                if p00[3] == 255 && p10[3] == 255 && p01[3] == 255 && p11[3] == 255 {
                    dst_px[0] = (p00[0] as f32 * w00
                        + p10[0] as f32 * w10
                        + p01[0] as f32 * w01
                        + p11[0] as f32 * w11)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    dst_px[1] = (p00[1] as f32 * w00
                        + p10[1] as f32 * w10
                        + p01[1] as f32 * w01
                        + p11[1] as f32 * w11)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    dst_px[2] = (p00[2] as f32 * w00
                        + p10[2] as f32 * w10
                        + p01[2] as f32 * w01
                        + p11[2] as f32 * w11)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    dst_px[3] = 255;
                } else {
                    // Premultiplied interpolation avoids dark halos near transparent edges.
                    let a00 = (p00[3] as f32) * w00;
                    let a10 = (p10[3] as f32) * w10;
                    let a01 = (p01[3] as f32) * w01;
                    let a11 = (p11[3] as f32) * w11;
                    let a_sum = a00 + a10 + a01 + a11;
                    if a_sum <= 1e-6 {
                        dst_px.copy_from_slice(&[0, 0, 0, 0]);
                    } else {
                        let inv_a = 1.0 / a_sum;
                        for ch in 0..3 {
                            let c = (p00[ch] as f32 * a00
                                + p10[ch] as f32 * a10
                                + p01[ch] as f32 * a01
                                + p11[ch] as f32 * a11)
                                * inv_a;
                            dst_px[ch] = c.round().clamp(0.0, 255.0) as u8;
                        }
                        dst_px[3] = a_sum.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }

        Some(RgbaImage {
            width: dst_w,
            height: dst_h,
            data: out,
        })
    }

    /// Alpha-blends `src` onto `self` at `(dst_x, dst_y)` using Porter-Duff source-over (clamped).
    /// Opaque source pixels (`a == 255`) overwrite directly; transparent pixels (`a == 0`) leave
    /// destination pixels untouched.
    pub fn blit(&mut self, src: &RgbaImage, dst_x: i32, dst_y: i32) {
        if self.width == 0 || self.height == 0 || src.width == 0 || src.height == 0 {
            return;
        }
        let dx0 = i64::from(dst_x).max(0);
        let dy0 = i64::from(dst_y).max(0);
        let dx1 = (i64::from(dst_x) + i64::from(src.width)).min(i64::from(self.width));
        let dy1 = (i64::from(dst_y) + i64::from(src.height)).min(i64::from(self.height));
        if dx1 <= dx0 || dy1 <= dy0 {
            return;
        }

        let sx0 = (dx0 - i64::from(dst_x)) as usize;
        let sy0 = (dy0 - i64::from(dst_y)) as usize;
        let copy_w = (dx1 - dx0) as usize;
        let copy_h = (dy1 - dy0) as usize;
        let dst_x0 = dx0 as usize;
        let dst_y0 = dy0 as usize;

        let src_stride = (src.width as usize) * 4;
        let dst_stride = (self.width as usize) * 4;

        for row in 0..copy_h {
            let src_row = &src.data[(sy0 + row) * src_stride + sx0 * 4..];
            let dst_row = &mut self.data[(dst_y0 + row) * dst_stride + dst_x0 * 4..];
            for col in 0..copy_w {
                let s = &src_row[col * 4..col * 4 + 4];
                let d = &mut dst_row[col * 4..col * 4 + 4];
                let sa = s[3];
                if sa == 0 {
                    continue;
                }
                if sa == 255 || d[3] == 0 {
                    d.copy_from_slice(s);
                    continue;
                }
                let sa_f = sa as f32 / 255.0;
                let da_f = d[3] as f32 / 255.0;
                let inv_sa = 1.0 - sa_f;
                let out_a = sa_f + da_f * inv_sa;
                let inv_out_a = 1.0 / out_a;
                let da_term = da_f * inv_sa;
                for ch in 0..3 {
                    let c = (s[ch] as f32 * sa_f + d[ch] as f32 * da_term) * inv_out_a;
                    d[ch] = c.round().clamp(0.0, 255.0) as u8;
                }
                d[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn checked_rgba_len(width: u32, height: u32) -> Result<usize, ImageError> {
    if width == 0 || height == 0 {
        return Err(ImageError::InvalidDimensions { width, height });
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or(ImageError::InvalidDimensions { width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_and_color_helpers() {
        let p1 = PointF::new(1.0, 2.0);
        let p2 = p1.offset(3.0, 4.0);
        assert_eq!(p2, PointF::new(4.0, 6.0));
        assert!((p1.distance_to(p2) - 5.0).abs() < 1e-5);

        let r1 = RectI::from_ltrb(10, 20, 50, 80);
        assert_eq!(r1.width, 40);
        assert_eq!(r1.height, 60);
        assert!(r1.contains_point(PointI::new(10, 20)));
        assert!(!r1.contains_point(PointI::new(50, 80)));
        assert_eq!(
            r1.intersect(RectI::new(30, 50, 40, 50)),
            Some(RectI::new(30, 50, 20, 30))
        );
        assert_eq!(r1.intersect(RectI::new(100, 100, 10, 10)), None);
        assert_eq!(r1.inset(5, 10), RectI::new(15, 30, 30, 40));

        let rf = RectF::from_points(PointF::new(10.2, 20.8), PointF::new(2.5, 5.1));
        assert_eq!(rf.integral(), RectI::from_ltrb(2, 5, 11, 21));
        assert_eq!(rf.corners()[0], PointF::new(rf.min_x(), rf.min_y()));
        assert_eq!(rf.corners()[2], PointF::new(rf.max_x(), rf.max_y()));

        assert_eq!(RgbaColor::rgb(255, 10, 0).to_hex(), "#FF0A00");
        assert!(RgbaColor::WHITE.is_light());
        assert!(!RgbaColor::BLACK.is_light());
        assert!(!RgbaColor::rgb(255, 0, 0).is_light());
        assert_eq!(RgbaColor::WHITE.with_alpha(0.5).a, 128);
    }

    #[test]
    fn bgra_round_trip_and_validation() {
        let mut img = RgbaImage::solid(2, 2, RgbaColor::BLACK);
        img.set_pixel(0, 0, RgbaColor::rgba(10, 20, 30, 255));
        img.set_pixel(1, 0, RgbaColor::rgba(40, 50, 60, 128));
        img.set_pixel(0, 1, RgbaColor::rgba(70, 80, 90, 64));
        img.set_pixel(1, 1, RgbaColor::rgba(100, 110, 120, 0));

        let bgra = img.to_bgra_top_down();
        assert_eq!(&bgra[0..4], &[30, 20, 10, 255]);
        assert_eq!(&bgra[4..8], &[60, 50, 40, 128]);

        let round_trip = RgbaImage::from_bgra_top_down(2, 2, &bgra).unwrap();
        assert_eq!(round_trip, img);

        assert_eq!(
            RgbaImage::from_bgra_top_down(0, 2, &[]),
            Err(ImageError::InvalidDimensions {
                width: 0,
                height: 2
            })
        );
        assert_eq!(
            RgbaImage::from_bgra_top_down(2, 2, &[0; 8]),
            Err(ImageError::BufferSizeMismatch {
                expected: 16,
                actual: 8
            })
        );
    }

    #[test]
    fn pixel_and_crop_clamping_zero_panics() {
        let mut img = RgbaImage::solid(4, 3, RgbaColor::BLACK);
        for y in 0..3 {
            for x in 0..4 {
                img.set_pixel(
                    x,
                    y,
                    RgbaColor::rgba((x * 10) as u8, (y * 20) as u8, 99, 255),
                );
            }
        }
        // Out-of-bounds set/get never panics.
        img.set_pixel(4, 0, RgbaColor::WHITE);
        img.set_pixel(0, 3, RgbaColor::WHITE);
        assert_eq!(img.pixel(4, 0), None);
        assert_eq!(img.pixel(0, 3), None);

        // Partial out-of-bounds crop clamps cleanly.
        let cropped = img.crop(RectI::new(-2, -1, 4, 3)).unwrap();
        assert_eq!(cropped.size(), SizeU::new(2, 2));
        assert_eq!(cropped.pixel(0, 0), img.pixel(0, 0));
        assert_eq!(cropped.pixel(1, 1), img.pixel(1, 1));

        // Crop extending past bottom-right clamps cleanly.
        let br = img.crop(RectI::new(2, 1, 10, 10)).unwrap();
        assert_eq!(br.size(), SizeU::new(2, 2));
        assert_eq!(br.pixel(0, 0), img.pixel(2, 1));
        assert_eq!(br.pixel(1, 1), img.pixel(3, 2));

        // Disjoint / empty / zero-size crops return None.
        assert_eq!(img.crop(RectI::new(4, 0, 2, 2)), None);
        assert_eq!(img.crop(RectI::new(-5, -5, 2, 2)), None);
        assert_eq!(img.crop(RectI::new(1, 1, 0, 2)), None);
        assert_eq!(img.crop(RectI::new(1, 1, -3, 2)), None);
        let empty = RgbaImage::solid(0, 0, RgbaColor::BLACK);
        assert_eq!(empty.crop(RectI::new(0, 0, 1, 1)), None);
    }

    #[test]
    fn resize_bilinear_accuracy_and_edges() {
        let solid = RgbaImage::solid(10, 8, RgbaColor::rgba(123, 45, 67, 255));
        let half = solid.resize_bilinear(5, 4).unwrap();
        assert_eq!(half.size(), SizeU::new(5, 4));
        assert_eq!(half.pixel(2, 2), Some(RgbaColor::rgba(123, 45, 67, 255)));

        let same = solid.resize_bilinear(10, 8).unwrap();
        assert_eq!(same, solid);

        // 2x1 black-white horizontal pair resized to 1x1 averages to ~128.
        let mut bw = RgbaImage::solid(2, 1, RgbaColor::BLACK);
        bw.set_pixel(1, 0, RgbaColor::WHITE);
        let avg = bw.resize_bilinear(1, 1).unwrap();
        let px = avg.pixel(0, 0).unwrap();
        assert!((px.r as i32 - 128).abs() <= 1);
        assert_eq!(px.a, 255);

        // Transparent black next to opaque red shouldn't darken red channel.
        let mut edge = RgbaImage::solid(2, 1, RgbaColor::TRANSPARENT);
        edge.set_pixel(1, 0, RgbaColor::rgb(255, 0, 0));
        let blended = edge.resize_bilinear(1, 1).unwrap();
        let bpx = blended.pixel(0, 0).unwrap();
        assert_eq!(bpx.r, 255);
        assert_eq!(bpx.g, 0);
        assert_eq!(bpx.b, 0);
        assert!((bpx.a as i32 - 128).abs() <= 1);

        assert_eq!(solid.resize_bilinear(0, 5), None);
        assert_eq!(solid.resize_bilinear(5, 0), None);
        assert_eq!(
            RgbaImage::solid(0, 0, RgbaColor::BLACK).resize_bilinear(4, 4),
            None
        );
    }

    #[test]
    fn blit_alpha_blending_and_clamping() {
        let mut dst = RgbaImage::solid(4, 4, RgbaColor::rgb(0, 0, 200));
        let mut src = RgbaImage::solid(2, 2, RgbaColor::TRANSPARENT);
        src.set_pixel(0, 0, RgbaColor::rgb(200, 0, 0)); // opaque red
        src.set_pixel(1, 0, RgbaColor::rgba(200, 0, 0, 128)); // ~50% red over blue
        src.set_pixel(0, 1, RgbaColor::TRANSPARENT); // unchanged
        src.set_pixel(1, 1, RgbaColor::rgba(0, 255, 0, 255)); // opaque green

        dst.blit(&src, 1, 1);

        assert_eq!(dst.pixel(1, 1), Some(RgbaColor::rgb(200, 0, 0)));
        let mid = dst.pixel(2, 1).unwrap();
        assert!((mid.r as i32 - 100).abs() <= 1);
        assert_eq!(mid.g, 0);
        assert!((mid.b as i32 - 100).abs() <= 1);
        assert_eq!(mid.a, 255);
        assert_eq!(dst.pixel(1, 2), Some(RgbaColor::rgb(0, 0, 200)));
        assert_eq!(dst.pixel(2, 2), Some(RgbaColor::rgb(0, 255, 0)));

        // Negative offset clamping & out-of-bounds never panics.
        let marker = RgbaImage::solid(3, 3, RgbaColor::WHITE);
        dst.blit(&marker, -2, -2);
        assert_eq!(dst.pixel(0, 0), Some(RgbaColor::WHITE));
        assert_eq!(dst.pixel(1, 0), Some(RgbaColor::rgb(0, 0, 200)));

        dst.blit(&marker, 100, 100);
        dst.blit(&marker, -100, -100);
        dst.blit(&RgbaImage::solid(0, 0, RgbaColor::WHITE), 0, 0);
    }
}
