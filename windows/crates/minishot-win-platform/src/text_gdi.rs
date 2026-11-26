//! Native Win32 GDI text measurement & antialiased alpha rasterization (Segoe UI / Microsoft YaHei)
//! implementing `minishot_canvas::TextRasterizer`.

use minishot_canvas::{RasterizedGlyphs, TextMetrics, TextRasterizer, TextStyle};

#[derive(Debug, Default, Clone, Copy)]
pub struct GdiTextRasterizer;

impl TextRasterizer for GdiTextRasterizer {
    fn measure(&self, text: &str, style: TextStyle) -> TextMetrics {
        let _ = (text, style);
        todo!("Stage 2 minishot-win-platform: implement GdiTextRasterizer::measure")
    }

    fn rasterize(&self, text: &str, style: TextStyle) -> Option<RasterizedGlyphs> {
        let _ = (text, style);
        todo!("Stage 2 minishot-win-platform: implement GdiTextRasterizer::rasterize")
    }

    fn default_line_height(&self, font_size: f32) -> f32 {
        let _ = font_size;
        todo!("Stage 2 minishot-win-platform: implement GdiTextRasterizer::default_line_height")
    }
}
