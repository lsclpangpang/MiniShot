//! Pluggable text measurement and rasterization trait.
//!
//! On Windows, `minishot_win_platform::text_gdi::GdiTextRasterizer` renders crisp Segoe UI /
//! Microsoft YaHei glyphs (including CJK). On macOS/headless tests, `FallbackTextRasterizer`
//! provides a deterministic dependency-free software bitmap font.

use minishot_core::{RgbaImage, SizeF};

use crate::model::AnnotationColor;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Font size in logical DIPs.
    pub font_size: f32,
    pub bold: bool,
    pub color: AnnotationColor,
    /// Display pixel scale factor (`monitor_dpi / 96.0`).
    pub scale: f32,
}

impl TextStyle {
    pub const fn new(font_size: f32, bold: bool, color: AnnotationColor, scale: f32) -> Self {
        Self {
            font_size,
            bold,
            color,
            scale,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
    pub line_height: f32,
}

#[derive(Debug, Clone)]
pub struct RasterizedGlyphs {
    /// Physical-pixel RGBA8 image rendered at `style.scale`.
    pub image: RgbaImage,
    /// Logical DIP size corresponding to `image`.
    pub logical_size: SizeF,
}

pub trait TextRasterizer: Send + Sync {
    fn measure(&self, text: &str, style: TextStyle) -> TextMetrics;
    fn rasterize(&self, text: &str, style: TextStyle) -> Option<RasterizedGlyphs>;
    fn default_line_height(&self, font_size: f32) -> f32;
}

/// Deterministic built-in software font rasterizer for headless/macOS unit tests and fallback.
#[derive(Debug, Default, Clone, Copy)]
pub struct FallbackTextRasterizer;

impl TextRasterizer for FallbackTextRasterizer {
    fn measure(&self, text: &str, style: TextStyle) -> TextMetrics {
        let _ = (text, style);
        todo!("Stage 2 minishot-canvas: implement FallbackTextRasterizer::measure")
    }

    fn rasterize(&self, text: &str, style: TextStyle) -> Option<RasterizedGlyphs> {
        let _ = (text, style);
        todo!("Stage 2 minishot-canvas: implement FallbackTextRasterizer::rasterize")
    }

    fn default_line_height(&self, font_size: f32) -> f32 {
        (font_size * 1.3).ceil()
    }
}
