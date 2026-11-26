//! Native Win32 GDI text measurement & antialiased alpha rasterization (Segoe UI / Microsoft YaHei)
//! implementing `minishot_canvas::TextRasterizer`.
//!
//! Uses a thread-local GDI resource & glyph cache (reusable `MemoryDc`, cached `HFONT`s, and
//! bounded measure/rasterization caches) so drag frames avoid recreating DCs and fonts per frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr;

use minishot_canvas::{RasterizedGlyphs, TextMetrics, TextRasterizer, TextStyle};
use minishot_core::{RgbaImage, SizeF};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CreateDIBSection, CreateFontW, DrawTextW, GdiFlush, GetTextMetricsW, SetBkMode, SetTextColor,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOCLIP, DT_NOPREFIX,
    DT_SINGLELINE, DT_TOP, FF_SWISS, FW_BOLD, FW_NORMAL, OUT_TT_PRECIS, RGBQUAD, TEXTMETRICW,
    TRANSPARENT,
};

use crate::raii::{MemoryDc, OwnedBitmap, OwnedFont, SelectedObject};
use crate::util::{checked_rgba_byte_len, normalize_line_breaks, tint_white_on_black_bgra_to_rgba};
use crate::{to_wide_null, PlatformError};

const UI_FONT_FAMILY: &str = "Segoe UI";
const WHITE_COLORREF: u32 = 0x00FF_FFFF;
const MAX_FONT_CACHE: usize = 32;
const MAX_MEASURE_CACHE: usize = 128;
const MAX_GLYPH_CACHE: usize = 128;

#[derive(Debug, Default, Clone, Copy)]
pub struct GdiTextRasterizer;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MeasureCacheKey {
    text: String,
    font_size_px: i32,
    bold: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    text: String,
    font_size_px: i32,
    bold: bool,
    color: [u8; 4],
}

/// Thread-local reusable GDI DC, font handles, and bounded measure/glyph caches.
///
/// Field declaration order guarantees all `OwnedFont` handles drop before `mem_dc`; `SelectedObject`
/// guards always restore the stock font before any function returns, so no cached font is ever
/// left selected in `mem_dc` between calls.
struct GdiCache {
    fonts: HashMap<(i32, bool), OwnedFont>,
    measure_cache: HashMap<MeasureCacheKey, (i32, i32, i32)>,
    glyph_cache: HashMap<GlyphCacheKey, RgbaImage>,
    mem_dc: MemoryDc,
}

impl GdiCache {
    fn new() -> Result<Self, PlatformError> {
        Ok(Self {
            fonts: HashMap::new(),
            measure_cache: HashMap::new(),
            glyph_cache: HashMap::new(),
            mem_dc: MemoryDc::compatible_with(ptr::null_mut())?,
        })
    }

    fn ensure_font(&mut self, font_size_px: i32, bold: bool) -> Result<(), PlatformError> {
        let key = (font_size_px, bold);
        if !self.fonts.contains_key(&key) {
            if self.fonts.len() >= MAX_FONT_CACHE {
                self.fonts.clear();
            }
            let font = create_ui_font(font_size_px, bold)?;
            self.fonts.insert(key, font);
        }
        Ok(())
    }
}

thread_local! {
    static GDI_CACHE: RefCell<Option<GdiCache>> = const { RefCell::new(None) };
}

fn safe_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn create_ui_font(font_size_px: i32, bold: bool) -> Result<OwnedFont, PlatformError> {
    let face_w = to_wide_null(UI_FONT_FAMILY);
    let height = -font_size_px.max(1);
    let weight = if bold { FW_BOLD } else { FW_NORMAL } as i32;
    // SAFETY: `face_w` is NUL-terminated UTF-16. `DEFAULT_CHARSET` enables automatic Windows
    // font-linking from Segoe UI to Microsoft YaHei for CJK glyphs, and `ANTIALIASED_QUALITY`
    // yields grayscale coverage free of ClearType subpixel color fringes.
    let raw = unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_SWISS) as u32,
            face_w.as_ptr(),
        )
    };
    OwnedFont::from_raw(raw, "CreateFontW")
}

fn query_text_metrics(dc: &MemoryDc) -> Option<TEXTMETRICW> {
    // SAFETY: `TEXTMETRICW` is a plain Win32 C struct of integers.
    let mut tm: TEXTMETRICW = unsafe { zeroed() };
    // SAFETY: `dc` is valid and `tm` is a writable stack struct.
    if unsafe { GetTextMetricsW(dc.raw(), &mut tm) } != 0 {
        Some(tm)
    } else {
        None
    }
}

fn measure_lines_px(dc: &MemoryDc, lines: &[&str], font_size_px: i32) -> (i32, i32, i32) {
    let tm = query_text_metrics(dc);
    let line_height_px = tm
        .map(|m| m.tmHeight.saturating_add(m.tmExternalLeading))
        .unwrap_or_else(|| ((font_size_px as f32) * 1.3).ceil() as i32)
        .max(1);
    let overhang = tm.map(|m| m.tmOverhang.max(0)).unwrap_or(0);

    let mut max_width: i32 = 0;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let wide: Vec<u16> = line.encode_utf16().collect();
        let Ok(char_len) = i32::try_from(wide.len()) else {
            continue;
        };
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `wide` contains `char_len` valid UTF-16 code units.
        unsafe {
            DrawTextW(
                dc.raw(),
                wide.as_ptr(),
                char_len,
                &mut rc,
                DT_CALCRECT | DT_NOPREFIX | DT_SINGLELINE | DT_LEFT | DT_TOP,
            );
        }
        let w = rc.right.saturating_sub(rc.left).saturating_add(overhang);
        if w > max_width {
            max_width = w;
        }
    }

    let line_count = i32::try_from(lines.len().max(1)).unwrap_or(i32::MAX);
    let total_height = line_count.saturating_mul(line_height_px);
    (max_width, total_height, line_height_px)
}

fn rasterize_with_dc_and_font(
    mem_dc: &MemoryDc,
    font: &OwnedFont,
    text: &str,
    font_size_px: i32,
    color: minishot_core::RgbaColor,
) -> Option<RgbaImage> {
    let _sel_font = SelectedObject::select_font(mem_dc, font).ok()?;

    let normalized = normalize_line_breaks(text);
    let lines: Vec<&str> = normalized.split('\n').collect();
    let (width_px, height_px, line_height_px) = measure_lines_px(mem_dc, &lines, font_size_px);
    if width_px <= 0 || height_px <= 0 {
        return None;
    }

    // Pad symmetrically by 1px on both left and right so bold/antialiased glyph overhangs are
    // never clipped and centered glyphs (such as Counter numerals) stay optically centered.
    let bmp_w_i32 = width_px.checked_add(2)?;
    let bmp_h_i32 = height_px;
    let bmp_w = u32::try_from(bmp_w_i32).ok()?;
    let bmp_h = u32::try_from(bmp_h_i32).ok()?;
    let byte_len = checked_rgba_byte_len(bmp_w, bmp_h).ok()?;

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bmp_w_i32,
            biHeight: -bmp_h_i32, // Top-down 32bpp DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }],
    };

    let mut bits_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: `mem_dc` is valid and `bmi` specifies a top-down 32bpp DIBSection.
    let raw_bmp = unsafe {
        CreateDIBSection(
            mem_dc.raw(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits_ptr,
            ptr::null_mut(),
            0,
        )
    };
    let bitmap = OwnedBitmap::from_raw(raw_bmp, "CreateDIBSection").ok()?;
    if bits_ptr.is_null() {
        return None;
    }

    let _sel_bmp = SelectedObject::select_bitmap(mem_dc, &bitmap).ok()?;

    // SAFETY: Zero-fills the entire `byte_len` DIB pixel buffer to pure black.
    unsafe {
        ptr::write_bytes(bits_ptr.cast::<u8>(), 0, byte_len);
        SetBkMode(mem_dc.raw(), TRANSPARENT as i32);
        SetTextColor(mem_dc.raw(), WHITE_COLORREF);
    }

    for (idx, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let wide: Vec<u16> = line.encode_utf16().collect();
        let Ok(char_len) = i32::try_from(wide.len()) else {
            continue;
        };
        let top = (idx as i32).saturating_mul(line_height_px);
        let mut rc = RECT {
            left: 1,
            top,
            right: bmp_w_i32,
            bottom: top.saturating_add(line_height_px),
        };
        // SAFETY: Draws white antialiased text onto the black DIB background.
        unsafe {
            DrawTextW(
                mem_dc.raw(),
                wide.as_ptr(),
                char_len,
                &mut rc,
                DT_LEFT | DT_TOP | DT_NOPREFIX | DT_SINGLELINE | DT_NOCLIP,
            );
        }
    }

    // SAFETY: Ensure GDI finishes writing into the DIB memory before reading it.
    unsafe {
        GdiFlush();
    }

    // SAFETY: `bits_ptr` points to `byte_len` valid bytes owned by `bitmap`.
    let bgra = unsafe { std::slice::from_raw_parts(bits_ptr.cast::<u8>(), byte_len) };
    tint_white_on_black_bgra_to_rgba(bmp_w, bmp_h, bgra, color).ok()
}

fn measure_uncached(text: &str, font_size_px: i32, bold: bool) -> Option<(i32, i32, i32)> {
    let mem_dc = MemoryDc::compatible_with(ptr::null_mut()).ok()?;
    let font = create_ui_font(font_size_px, bold).ok()?;
    let _sel_font = SelectedObject::select_font(&mem_dc, &font).ok()?;
    let normalized = normalize_line_breaks(text);
    let lines: Vec<&str> = if normalized.is_empty() {
        vec![""]
    } else {
        normalized.split('\n').collect()
    };
    Some(measure_lines_px(&mem_dc, &lines, font_size_px))
}

impl TextRasterizer for GdiTextRasterizer {
    fn measure(&self, text: &str, style: TextStyle) -> TextMetrics {
        let scale = safe_scale(style.scale);
        let font_size_px = (style.font_size.max(1.0) * scale).round().max(1.0) as i32;

        let px_dims = GDI_CACHE.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                return measure_uncached(text, font_size_px, style.bold);
            };
            if slot.is_none() {
                *slot = GdiCache::new().ok();
            }
            let cache = slot.as_mut()?;
            let key = MeasureCacheKey {
                text: text.to_owned(),
                font_size_px,
                bold: style.bold,
            };
            if let Some(&cached) = cache.measure_cache.get(&key) {
                return Some(cached);
            }
            cache.ensure_font(font_size_px, style.bold).ok()?;
            let dims = {
                let font = cache.fonts.get(&(font_size_px, style.bold))?;
                let _sel_font = SelectedObject::select_font(&cache.mem_dc, font).ok()?;
                let normalized = normalize_line_breaks(text);
                let lines: Vec<&str> = if normalized.is_empty() {
                    vec![""]
                } else {
                    normalized.split('\n').collect()
                };
                measure_lines_px(&cache.mem_dc, &lines, font_size_px)
            };
            if cache.measure_cache.len() >= MAX_MEASURE_CACHE {
                cache.measure_cache.clear();
            }
            cache.measure_cache.insert(key, dims);
            Some(dims)
        });

        let Some((width_px, height_px, line_height_px)) = px_dims else {
            let lh = self.default_line_height(style.font_size);
            return TextMetrics {
                width: 0.0,
                height: lh,
                line_height: lh,
            };
        };

        TextMetrics {
            width: width_px as f32 / scale,
            height: height_px as f32 / scale,
            line_height: line_height_px as f32 / scale,
        }
    }

    fn rasterize(&self, text: &str, style: TextStyle) -> Option<RasterizedGlyphs> {
        if text.is_empty() {
            return None;
        }

        let scale = safe_scale(style.scale);
        let font_size_px = (style.font_size.max(1.0) * scale).round().max(1.0) as i32;

        let image = GDI_CACHE.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                let mem_dc = MemoryDc::compatible_with(ptr::null_mut()).ok()?;
                let font = create_ui_font(font_size_px, style.bold).ok()?;
                return rasterize_with_dc_and_font(&mem_dc, &font, text, font_size_px, style.color);
            };
            if slot.is_none() {
                *slot = GdiCache::new().ok();
            }
            let cache = slot.as_mut()?;
            let key = GlyphCacheKey {
                text: text.to_owned(),
                font_size_px,
                bold: style.bold,
                color: [style.color.r, style.color.g, style.color.b, style.color.a],
            };
            if let Some(cached) = cache.glyph_cache.get(&key) {
                return Some(cached.clone());
            }
            cache.ensure_font(font_size_px, style.bold).ok()?;
            let rendered = {
                let font = cache.fonts.get(&(font_size_px, style.bold))?;
                rasterize_with_dc_and_font(&cache.mem_dc, font, text, font_size_px, style.color)?
            };
            if cache.glyph_cache.len() >= MAX_GLYPH_CACHE {
                cache.glyph_cache.clear();
            }
            cache.glyph_cache.insert(key, rendered.clone());
            Some(rendered)
        })?;

        let logical_size = SizeF::new(image.width() as f32 / scale, image.height() as f32 / scale);
        Some(RasterizedGlyphs {
            image,
            logical_size,
        })
    }

    fn default_line_height(&self, font_size: f32) -> f32 {
        let clamped = font_size.max(1.0);
        let fallback = (clamped * 1.3).ceil();
        let font_size_px = clamped.round().max(1.0) as i32;

        // Match `TextAnnotation` and `InlineTextEditor`, which always use bold UI text.
        GDI_CACHE.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                let Ok(mem_dc) = MemoryDc::compatible_with(ptr::null_mut()) else {
                    return fallback;
                };
                let Ok(font) = create_ui_font(font_size_px, true) else {
                    return fallback;
                };
                let Ok(_sel_font) = SelectedObject::select_font(&mem_dc, &font) else {
                    return fallback;
                };
                return query_text_metrics(&mem_dc)
                    .map(|tm| tm.tmHeight.saturating_add(tm.tmExternalLeading).max(1) as f32)
                    .unwrap_or(fallback);
            };
            if slot.is_none() {
                *slot = GdiCache::new().ok();
            }
            let Some(cache) = slot.as_mut() else {
                return fallback;
            };
            if cache.ensure_font(font_size_px, true).is_err() {
                return fallback;
            }
            let Some(font) = cache.fonts.get(&(font_size_px, true)) else {
                return fallback;
            };
            let Ok(_sel_font) = SelectedObject::select_font(&cache.mem_dc, font) else {
                return fallback;
            };
            query_text_metrics(&cache.mem_dc)
                .map(|tm| tm.tmHeight.saturating_add(tm.tmExternalLeading).max(1) as f32)
                .unwrap_or(fallback)
        })
    }
}
