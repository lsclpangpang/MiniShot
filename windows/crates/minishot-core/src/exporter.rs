//! PNG / JPEG image encoding with physical DPI metadata and collision-free output filenames.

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

/// Encodes `image` as PNG with a `pHYs` chunk matching `BASE_DPI * scale`.
pub fn encode_png(image: &RgbaImage, scale: f32) -> Result<Vec<u8>, ExportError> {
    let _ = (image, scale);
    todo!("Stage 2 minishot-core: implement encode_png")
}

/// Encodes `image` as RGB JPEG (composited over white if alpha < 255) with JFIF DPI `BASE_DPI * scale`.
pub fn encode_jpeg(image: &RgbaImage, scale: f32, quality: u8) -> Result<Vec<u8>, ExportError> {
    let _ = (image, scale, quality);
    todo!("Stage 2 minishot-core: implement encode_jpeg")
}

/// Computes `MiniShot_{stamp}.{ext}`, adding `-1`, `-2`, ... if the file already exists.
pub fn next_output_path(dir: &Path, stamp: &str, format: ImageFormat) -> PathBuf {
    let _ = (dir, stamp, format);
    todo!("Stage 2 minishot-core: implement next_output_path")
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
    let _ = (image, scale, dir, format);
    todo!("Stage 2 minishot-core: implement save_to_directory")
}
