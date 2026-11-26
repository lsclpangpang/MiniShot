//! PNG / JPEG image encoding with physical DPI metadata and collision-free output filenames.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::image::RgbaImage;
use crate::settings::ImageFormat;

/// Standard Windows logical DPI baseline (100% scale = 96 DPI).
pub const BASE_DPI: f32 = 96.0;
/// Parity with macOS `kCGImageDestinationLossyCompressionQuality = 0.9`.
pub const JPEG_QUALITY: u8 = 90;

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("failed to write image file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to encode image: {0}")]
    Encode(String),
}

fn effective_dpi(scale: f32) -> f32 {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    BASE_DPI * s
}

/// Encodes `image` as PNG with a `pHYs` chunk matching `BASE_DPI * scale`.
pub fn encode_png(image: &RgbaImage, scale: f32) -> Result<Vec<u8>, ExportError> {
    if image.width() == 0 || image.height() == 0 {
        return Err(ExportError::Encode(
            "image dimensions must be non-zero".to_string(),
        ));
    }

    // PNG pHYs uses pixels per meter (1 inch = 0.0254 m).
    let dpi = effective_dpi(scale);
    let ppm = (f64::from(dpi) / 0.0254)
        .round()
        .clamp(1.0, f64::from(u32::MAX)) as u32;

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: ppm,
            yppu: ppm,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder
            .write_header()
            .map_err(|e| ExportError::Encode(e.to_string()))?;
        writer
            .write_image_data(image.data())
            .map_err(|e| ExportError::Encode(e.to_string()))?;
    }
    Ok(out)
}

/// Encodes `image` as RGB JPEG (composited over white if alpha < 255) with JFIF DPI `BASE_DPI * scale`.
pub fn encode_jpeg(image: &RgbaImage, scale: f32, quality: u8) -> Result<Vec<u8>, ExportError> {
    if image.width() == 0 || image.height() == 0 {
        return Err(ExportError::Encode(
            "image dimensions must be non-zero".to_string(),
        ));
    }
    let width = u16::try_from(image.width())
        .map_err(|_| ExportError::Encode(format!("JPEG width {} exceeds 65535", image.width())))?;
    let height = u16::try_from(image.height()).map_err(|_| {
        ExportError::Encode(format!("JPEG height {} exceeds 65535", image.height()))
    })?;

    let pixel_count = (image.width() as usize) * (image.height() as usize);
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in image.data().as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        if a == 255 {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        } else if a == 0 {
            rgb.extend_from_slice(&[255, 255, 255]);
        } else {
            let inv_a = 255 - a;
            let r = ((u32::from(px[0]) * a + 255 * inv_a + 127) / 255) as u8;
            let g = ((u32::from(px[1]) * a + 255 * inv_a + 127) / 255) as u8;
            let b = ((u32::from(px[2]) * a + 255 * inv_a + 127) / 255) as u8;
            rgb.push(r);
            rgb.push(g);
            rgb.push(b);
        }
    }

    let dpi = effective_dpi(scale).round().clamp(1.0, f32::from(u16::MAX)) as u16;
    let quality = quality.clamp(1, 100);

    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    encoder.set_density(jpeg_encoder::Density::Inch { x: dpi, y: dpi });
    encoder
        .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| ExportError::Encode(e.to_string()))?;
    Ok(out)
}

/// Computes `MiniShot_{stamp}.{ext}`, adding `-1`, `-2`, ... if the file already exists.
pub fn next_output_path(dir: &Path, stamp: &str, format: ImageFormat) -> PathBuf {
    let ext = format.extension();
    let mut candidate = dir.join(format!("MiniShot_{stamp}.{ext}"));
    let mut n = 1u32;
    while candidate.exists() {
        candidate = dir.join(format!("MiniShot_{stamp}-{n}.{ext}"));
        n = n.saturating_add(1);
    }
    candidate
}

/// Local timestamp formatted as `yyyyMMdd_HHmmss`.
pub fn format_timestamp_now() -> String {
    chrono::Local::now().format("%Y%m%d_%H%M%S").to_string()
}

/// Encodes and saves `image` into `dir` using `MiniShot_YYYYMMDD_HHMMSS[-N].(png|jpg)`.
pub fn save_to_directory(
    image: &RgbaImage,
    scale: f32,
    dir: &Path,
    format: ImageFormat,
) -> Result<PathBuf, ExportError> {
    let bytes = match format {
        ImageFormat::Png => encode_png(image, scale)?,
        ImageFormat::Jpg => encode_jpeg(image, scale, JPEG_QUALITY)?,
    };

    std::fs::create_dir_all(dir)?;
    let stamp = format_timestamp_now();
    let ext = format.extension();

    let mut path = next_output_path(dir, &stamp, format);
    let mut n = 1u32;
    let mut file = loop {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => break f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                path = dir.join(format!("MiniShot_{stamp}-{n}.{ext}"));
                n = n.saturating_add(1);
            }
            Err(e) => return Err(e.into()),
        }
    };

    file.write_all(&bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::image::RgbaColor;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "minishot_core_exporter_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn encode_png_preserves_pixels_and_phys_dpi() {
        let mut img = RgbaImage::solid(8, 6, RgbaColor::rgba(12, 34, 56, 200));
        img.set_pixel(3, 2, RgbaColor::rgba(255, 128, 0, 255));

        for scale in [1.0f32, 1.5, 2.0] {
            let bytes = encode_png(&img, scale).unwrap();
            let decoder = png::Decoder::new(bytes.as_slice());
            let mut reader = decoder.read_info().unwrap();
            let info = reader.info();
            assert_eq!(info.width, 8);
            assert_eq!(info.height, 6);
            assert_eq!(info.color_type, png::ColorType::Rgba);

            let phys = info.pixel_dims.expect("pHYs chunk must be written");
            let expected_ppm = (f64::from(BASE_DPI * scale) / 0.0254).round() as u32;
            assert_eq!(phys.unit, png::Unit::Meter);
            assert_eq!(phys.xppu, expected_ppm);
            assert_eq!(phys.yppu, expected_ppm);

            let mut decoded = vec![0u8; reader.output_buffer_size()];
            let frame = reader.next_frame(&mut decoded).unwrap();
            assert_eq!(&decoded[..frame.buffer_size()], img.data());
        }
    }

    /// Parses JFIF APP0 DPI density `(units, x_dpi, y_dpi)` from JPEG bytes.
    fn parse_jfif_density(jpeg: &[u8]) -> Option<(u8, u16, u16)> {
        if jpeg.len() < 20 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
            return None;
        }
        // APP0 marker directly follows SOI.
        if jpeg[2] != 0xFF || jpeg[3] != 0xE0 {
            return None;
        }
        if &jpeg[6..11] != b"JFIF\0" {
            return None;
        }
        let units = jpeg[13];
        let x = u16::from_be_bytes([jpeg[14], jpeg[15]]);
        let y = u16::from_be_bytes([jpeg[16], jpeg[17]]);
        Some((units, x, y))
    }

    #[test]
    fn encode_jpeg_writes_jfif_dpi_and_composites_alpha_over_white() {
        let img = RgbaImage::solid(16, 16, RgbaColor::rgb(40, 120, 220));
        for scale in [1.0f32, 1.5, 2.0] {
            let bytes = encode_jpeg(&img, scale, JPEG_QUALITY).unwrap();
            assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
            assert_eq!(&bytes[bytes.len() - 2..], &[0xFF, 0xD9]);
            let expected_dpi = (BASE_DPI * scale).round() as u16;
            assert_eq!(
                parse_jfif_density(&bytes),
                Some((1, expected_dpi, expected_dpi))
            );
        }

        // Fully transparent black must composite to pure white.
        let transparent = RgbaImage::solid(16, 16, RgbaColor::rgba(0, 0, 0, 0));
        let white = RgbaImage::solid(16, 16, RgbaColor::WHITE);
        assert_eq!(
            encode_jpeg(&transparent, 1.0, JPEG_QUALITY).unwrap(),
            encode_jpeg(&white, 1.0, JPEG_QUALITY).unwrap()
        );

        // Semi-transparent red (a=128) composited over white equals rgb(255, 127, 127).
        let semi_red = RgbaImage::solid(16, 16, RgbaColor::rgba(255, 0, 0, 128));
        let blended_red = RgbaImage::solid(16, 16, RgbaColor::rgb(255, 127, 127));
        assert_eq!(
            encode_jpeg(&semi_red, 1.0, JPEG_QUALITY).unwrap(),
            encode_jpeg(&blended_red, 1.0, JPEG_QUALITY).unwrap()
        );

        // Zero-dimension images fail cleanly with Encode error.
        let empty = RgbaImage::solid(0, 0, RgbaColor::BLACK);
        assert!(matches!(
            encode_png(&empty, 1.0),
            Err(ExportError::Encode(_))
        ));
        assert!(matches!(
            encode_jpeg(&empty, 1.0, JPEG_QUALITY),
            Err(ExportError::Encode(_))
        ));
    }

    #[test]
    fn next_output_path_collision_handling() {
        let dir = unique_temp_dir("collision");
        std::fs::create_dir_all(&dir).unwrap();

        let p0 = next_output_path(&dir, "20260101_120000", ImageFormat::Png);
        assert_eq!(p0, dir.join("MiniShot_20260101_120000.png"));

        std::fs::write(&p0, b"x").unwrap();
        let p1 = next_output_path(&dir, "20260101_120000", ImageFormat::Png);
        assert_eq!(p1, dir.join("MiniShot_20260101_120000-1.png"));

        std::fs::write(&p1, b"x").unwrap();
        let p2 = next_output_path(&dir, "20260101_120000", ImageFormat::Png);
        assert_eq!(p2, dir.join("MiniShot_20260101_120000-2.png"));

        let jpg = next_output_path(&dir, "20260101_120000", ImageFormat::Jpg);
        assert_eq!(jpg, dir.join("MiniShot_20260101_120000.jpg"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_to_directory_creates_dir_and_writes_files() {
        let dir = unique_temp_dir("save").join("sub");
        let img = RgbaImage::solid(12, 10, RgbaColor::rgb(10, 200, 100));

        let p_png = save_to_directory(&img, 2.0, &dir, ImageFormat::Png).unwrap();
        assert!(p_png.exists());
        assert_eq!(p_png.extension().and_then(|s| s.to_str()), Some("png"));
        let png_bytes = std::fs::read(&p_png).unwrap();
        assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");

        // Second save in same directory produces a distinct path (never overwrites).
        let p_png2 = save_to_directory(&img, 2.0, &dir, ImageFormat::Png).unwrap();
        assert!(p_png2.exists());
        assert_ne!(p_png, p_png2);

        let p_jpg = save_to_directory(&img, 1.5, &dir, ImageFormat::Jpg).unwrap();
        assert!(p_jpg.exists());
        assert_eq!(p_jpg.extension().and_then(|s| s.to_str()), Some("jpg"));
        let jpg_bytes = std::fs::read(&p_jpg).unwrap();
        assert_eq!(parse_jfif_density(&jpg_bytes), Some((1, 144, 144)));

        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
