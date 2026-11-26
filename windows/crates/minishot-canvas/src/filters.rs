//! Pixel-level redaction filters: origin-aligned mosaic and edge-clamped separable Gaussian blur.

use minishot_core::{RectI, RgbaImage};

/// Generates a mosaic patch covering `pixel_rect` (clamped to `source`).
/// Block cells are aligned to image origin `(0, 0)` so moving a redaction does not shift mosaic blocks.
pub fn apply_mosaic_patch(
    source: &RgbaImage,
    pixel_rect: RectI,
    block_px: f32,
) -> Option<RgbaImage> {
    let _ = (source, pixel_rect, block_px);
    todo!("Stage 2 minishot-canvas: implement apply_mosaic_patch")
}

/// Generates a Gaussian-blurred patch covering `pixel_rect` (clamped to `source`).
/// Samples a padded neighborhood with clamped edge pixels so borders do not darken.
pub fn apply_blur_patch(
    source: &RgbaImage,
    pixel_rect: RectI,
    radius_px: f32,
) -> Option<RgbaImage> {
    let _ = (source, pixel_rect, radius_px);
    todo!("Stage 2 minishot-canvas: implement apply_blur_patch")
}
