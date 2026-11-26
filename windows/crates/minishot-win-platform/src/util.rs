//! Platform-independent helpers for Win32 data packing, pixel conversion, modifier mapping,
//! window filtering, and scroll delta distribution. Compiled on all targets so macOS host
//! `cargo test -p minishot-win-platform` thoroughly exercises the math and byte layouts.

use minishot_core::{Modifiers, RectI, RgbaColor, RgbaImage, BASE_DPI};

use crate::PlatformError;

pub const WIN32_MOD_ALT: u32 = 0x0001;
pub const WIN32_MOD_CONTROL: u32 = 0x0002;
pub const WIN32_MOD_SHIFT: u32 = 0x0004;
pub const WIN32_MOD_WIN: u32 = 0x0008;
pub const WIN32_MOD_NOREPEAT: u32 = 0x4000;

/// Minimum width/height (exclusive) in physical pixels for hover window snapping.
pub const MIN_WINDOW_SNAP_PX: i32 = 20;

/// Size in bytes of Win32 `BITMAPINFOHEADER`.
pub const BITMAPINFOHEADER_SIZE: usize = 40;

/// Converts `Modifiers` to Win32 `MOD_* | MOD_NOREPEAT` bitmask.
pub fn modifiers_to_win32_flags(modifiers: Modifiers) -> u32 {
    let mut flags = WIN32_MOD_NOREPEAT;
    if modifiers.contains(Modifiers::ALT) {
        flags |= WIN32_MOD_ALT;
    }
    if modifiers.contains(Modifiers::CTRL) {
        flags |= WIN32_MOD_CONTROL;
    }
    if modifiers.contains(Modifiers::SHIFT) {
        flags |= WIN32_MOD_SHIFT;
    }
    if modifiers.contains(Modifiers::WIN) {
        flags |= WIN32_MOD_WIN;
    }
    flags
}

/// Validates dimensions and computes `width * height * 4` without overflow.
pub fn checked_rgba_byte_len(width: u32, height: u32) -> Result<usize, PlatformError> {
    if width == 0 || height == 0 {
        return Err(PlatformError::Capture(format!(
            "image dimensions must be non-zero (got {width}x{height})"
        )));
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            PlatformError::Capture(format!("image buffer size overflow for {width}x{height}"))
        })
}

/// Converts a top-down 32bpp Win32 BGRA DIB buffer into an opaque RGBA8 `RgbaImage`.
///
/// GDI `BitBlt` frequently leaves the 4th byte as `0` on desktop surfaces, so alpha is forced
/// to `255` for screen captures.
pub fn bgra_top_down_to_rgba_opaque(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<RgbaImage, PlatformError> {
    let byte_len = checked_rgba_byte_len(width, height)?;
    if bgra.len() < byte_len {
        return Err(PlatformError::Capture(format!(
            "BGRA buffer too small: expected at least {byte_len} bytes, got {}",
            bgra.len()
        )));
    }
    let mut rgba = vec![0u8; byte_len];
    let (src_pixels, _) = bgra[..byte_len].as_chunks::<4>();
    let (dst_pixels, _) = rgba.as_chunks_mut::<4>();
    for (src, dst) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
        dst[0] = src[2]; // R
        dst[1] = src[1]; // G
        dst[2] = src[0]; // B
        dst[3] = 255; // Opaque alpha
    }
    Ok(RgbaImage::new(width, height, rgba)?)
}

/// Computes the 4-byte aligned row stride for a 24bpp BGR DIB bitmap.
pub fn dib_24bpp_stride(width: u32) -> Result<usize, PlatformError> {
    let row_bytes = (width as usize)
        .checked_mul(3)
        .ok_or_else(|| PlatformError::Clipboard("DIB row byte length overflow".to_string()))?;
    row_bytes
        .checked_add(3)
        .map(|n| n & !3)
        .ok_or_else(|| PlatformError::Clipboard("DIB row stride overflow".to_string()))
}

/// Converts a display scale factor (`dpi / 96.0`) into pixels-per-meter for `BITMAPINFOHEADER`.
pub fn scale_to_pixels_per_meter(scale: f32) -> i32 {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let dpi = BASE_DPI * safe_scale;
    ((dpi as f64) / 0.0254).round().clamp(1.0, i32::MAX as f64) as i32
}

/// Packs an `RgbaImage` as a standard Win32 `CF_DIB` payload: a 40-byte `BITMAPINFOHEADER`
/// followed by bottom-up 24bpp BGR rows padded to 4-byte boundaries.
///
/// Semi-transparent pixels are composited over white so legacy apps reading `CF_DIB` never
/// display black fringes; full alpha and DPI metadata are preserved alongside via `"PNG"`.
pub fn build_cf_dib_24bpp(image: &RgbaImage, scale: f32) -> Result<Vec<u8>, PlatformError> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Err(PlatformError::Clipboard(
            "cannot pack empty image into CF_DIB".to_string(),
        ));
    }
    let width_i32 = i32::try_from(width)
        .map_err(|_| PlatformError::Clipboard("image width exceeds i32::MAX".to_string()))?;
    let height_i32 = i32::try_from(height)
        .map_err(|_| PlatformError::Clipboard("image height exceeds i32::MAX".to_string()))?;

    let stride = dib_24bpp_stride(width)?;
    let pixel_bytes = stride
        .checked_mul(height as usize)
        .ok_or_else(|| PlatformError::Clipboard("DIB pixel payload size overflow".to_string()))?;
    let size_image = u32::try_from(pixel_bytes)
        .map_err(|_| PlatformError::Clipboard("DIB payload exceeds u32::MAX bytes".to_string()))?;
    let total_bytes = BITMAPINFOHEADER_SIZE
        .checked_add(pixel_bytes)
        .ok_or_else(|| PlatformError::Clipboard("DIB total allocation overflow".to_string()))?;

    let ppm = scale_to_pixels_per_meter(scale);
    let mut out = vec![0u8; total_bytes];

    // Write little-endian BITMAPINFOHEADER (40 bytes).
    out[0..4].copy_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes()); // biSize
    out[4..8].copy_from_slice(&width_i32.to_le_bytes()); // biWidth
    out[8..12].copy_from_slice(&height_i32.to_le_bytes()); // biHeight (> 0: bottom-up)
    out[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
    out[14..16].copy_from_slice(&24u16.to_le_bytes()); // biBitCount
    out[16..20].copy_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out[20..24].copy_from_slice(&size_image.to_le_bytes()); // biSizeImage
    out[24..28].copy_from_slice(&ppm.to_le_bytes()); // biXPelsPerMeter
    out[28..32].copy_from_slice(&ppm.to_le_bytes()); // biYPelsPerMeter
    out[32..36].copy_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out[36..40].copy_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let src = image.data();
    let src_row_bytes = (width as usize) * 4;
    let pixels_out = &mut out[BITMAPINFOHEADER_SIZE..];

    for dib_row in 0..(height as usize) {
        let src_y = (height as usize) - 1 - dib_row;
        let src_row = &src[src_row_bytes * src_y..src_row_bytes * (src_y + 1)];
        let dst_row = &mut pixels_out[stride * dib_row..stride * (dib_row + 1)];

        for x in 0..(width as usize) {
            let si = x * 4;
            let di = x * 3;
            let r = src_row[si];
            let g = src_row[si + 1];
            let b = src_row[si + 2];
            let a = src_row[si + 3];

            if a == 255 {
                dst_row[di] = b;
                dst_row[di + 1] = g;
                dst_row[di + 2] = r;
            } else {
                let alpha = a as u32;
                let inv = 255 - alpha;
                dst_row[di] = ((b as u32 * alpha + 255 * inv + 127) / 255) as u8;
                dst_row[di + 1] = ((g as u32 * alpha + 255 * inv + 127) / 255) as u8;
                dst_row[di + 2] = ((r as u32 * alpha + 255 * inv + 127) / 255) as u8;
            }
        }
    }

    Ok(out)
}

/// Encodes a NUL-terminated UTF-16LE byte buffer suitable for `CF_UNICODETEXT`.
pub fn encode_utf16le_null_bytes(text: &str) -> Result<Vec<u8>, PlatformError> {
    let wide = crate::to_wide_null(text);
    let byte_len = wide
        .len()
        .checked_mul(2)
        .ok_or_else(|| PlatformError::Clipboard("UTF-16 clipboard text too large".to_string()))?;
    let mut bytes = Vec::with_capacity(byte_len);
    for unit in wide {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(bytes)
}

/// Converts a top-down 32bpp BGRA buffer containing antialiased white text drawn on a black
/// background into a straight-alpha RGBA8 `RgbaImage` tinted with `color`.
pub fn tint_white_on_black_bgra_to_rgba(
    width: u32,
    height: u32,
    bgra: &[u8],
    color: RgbaColor,
) -> Result<RgbaImage, PlatformError> {
    let byte_len = checked_rgba_byte_len(width, height)?;
    if bgra.len() < byte_len {
        return Err(PlatformError::Capture(format!(
            "glyph BGRA buffer too small: expected at least {byte_len} bytes, got {}",
            bgra.len()
        )));
    }
    let mut rgba = vec![0u8; byte_len];
    let color_a = color.a as u32;
    let (src_pixels, _) = bgra[..byte_len].as_chunks::<4>();
    let (dst_pixels, _) = rgba.as_chunks_mut::<4>();
    for (src, dst) in src_pixels.iter().zip(dst_pixels.iter_mut()) {
        let b = src[0] as u32;
        let g = src[1] as u32;
        let r = src[2] as u32;
        // Standard Rec.601 luminance gives exact coverage for grayscale AA glyphs and clean
        // fallback even if a driver emits slightly different channel intensities.
        let coverage = (77 * r + 150 * g + 29 * b + 128) >> 8;
        let alpha = ((coverage * color_a + 127) / 255) as u8;
        if alpha > 0 {
            dst[0] = color.r;
            dst[1] = color.g;
            dst[2] = color.b;
            dst[3] = alpha;
        }
    }
    Ok(RgbaImage::new(width, height, rgba)?)
}

/// Normalizes `\r\n` and standalone `\r` line breaks to `\n`.
pub fn normalize_line_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Wraps an executable path in double quotes for `HKCU\...\Run` if not already quoted.
pub fn format_quoted_exe_path(exe_path: &str) -> String {
    let trimmed = exe_path.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        trimmed.to_string()
    } else {
        format!("\"{trimmed}\"")
    }
}

/// Splits `total_delta` across `chunks` wheel events without losing remainder units.
pub fn split_scroll_deltas(total_delta: i32, chunks: u32) -> Vec<i32> {
    if total_delta == 0 || chunks == 0 {
        return Vec::new();
    }
    let n = chunks as usize;
    let base = total_delta / (chunks as i32);
    let rem = total_delta % (chunks as i32);
    let step = if rem >= 0 { 1 } else { -1 };
    let extra_count = rem.unsigned_abs() as usize;

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let d = if i < extra_count { base + step } else { base };
        if d != 0 {
            out.push(d);
        }
    }
    out
}

/// Sleeps up to `duration_ms` in small slices, returning `false` immediately if `stop_flag` becomes `true`.
pub fn sleep_cancellable(duration_ms: u64, stop_flag: &std::sync::atomic::AtomicBool) -> bool {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    if stop_flag.load(Ordering::SeqCst) {
        return false;
    }
    if duration_ms == 0 {
        return true;
    }
    let deadline = Instant::now() + Duration::from_millis(duration_ms);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if stop_flag.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
    !stop_flag.load(Ordering::SeqCst)
}

/// Runs a cancellable chunked scroll sequence using injected cursor/wheel/sleep callbacks.
/// Returns `true` if the full scroll + post-delay completed without cancellation.
#[allow(clippy::too_many_arguments)]
pub fn run_chunked_scroll_with<FM, FW, FS>(
    cursor_x: i32,
    cursor_y: i32,
    total_delta: i32,
    chunks: u32,
    chunk_delay_ms: u64,
    post_delay_ms: u64,
    stop_flag: &std::sync::atomic::AtomicBool,
    mut move_cursor: FM,
    mut send_wheel: FW,
    mut sleep_ms: FS,
) -> bool
where
    FM: FnMut(i32, i32),
    FW: FnMut(i32),
    FS: FnMut(u64, &std::sync::atomic::AtomicBool) -> bool,
{
    use std::sync::atomic::Ordering;

    if stop_flag.load(Ordering::SeqCst) {
        return false;
    }
    move_cursor(cursor_x, cursor_y);

    let deltas = split_scroll_deltas(total_delta, chunks);
    for delta in deltas {
        if stop_flag.load(Ordering::SeqCst) {
            return false;
        }
        send_wheel(delta);
        if chunk_delay_ms > 0 && !sleep_ms(chunk_delay_ms, stop_flag) {
            return false;
        }
    }

    if post_delay_ms > 0 && !sleep_ms(post_delay_ms, stop_flag) {
        return false;
    }
    !stop_flag.load(Ordering::SeqCst)
}

/// Returns `true` for Windows desktop/shell window classes excluded from hover snapping.
pub fn should_skip_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Shell_Dim"
            | "EdgeUiInputTopWndClass"
            | "ForegroundStaging"
            | "Windows.Internal.Shell.TabProxyWindow"
    )
}

/// Returns `true` if `bounds` is large enough to be a snap-worthy window (> 20×20 px).
pub const fn is_snap_worthy_window_rect(bounds: RectI) -> bool {
    bounds.width > MIN_WINDOW_SNAP_PX && bounds.height > MIN_WINDOW_SNAP_PX
}
