//! Windows Win32 platform adapters for MiniShot:
//! DPI & monitor enumeration, BitBlt screen/region capture, DWM window enumeration,
//! global hotkeys, CF_DIB/PNG/Unicode clipboard, HKCU Run autostart, SendInput scrolling,
//! GDI text rasterizer, native dialogs, foreground focus save/restore, and single-instance mutex.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Win32 API `{api}` failed (last_error={code})")]
    Win32 { api: &'static str, code: u32 },
    #[error("hotkey registration failed for `{display}`")]
    HotKeyConflict { display: String },
    #[error("clipboard operation failed: {0}")]
    Clipboard(String),
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[error("export error: {0}")]
    Export(#[from] minishot_core::ExportError),
    #[error("image error: {0}")]
    Image(#[from] minishot_core::ImageError),
}

/// Encodes a Rust `&str` as a NUL-terminated UTF-16 `Vec<u16>` for Win32 `*W` APIs.
pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod util;

#[cfg(windows)]
pub(crate) mod raii;

#[cfg(windows)]
pub mod autostart;
#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod dialog;
#[cfg(windows)]
pub mod dpi;
#[cfg(windows)]
pub mod focus;
#[cfg(windows)]
pub mod hotkeys;
#[cfg(windows)]
pub mod scroll_input;
#[cfg(windows)]
pub mod single_instance;
#[cfg(windows)]
pub mod text_gdi;
#[cfg(windows)]
pub mod windows_enum;

#[cfg(test)]
mod tests {
    use minishot_core::{Modifiers, RectI, RgbaColor, RgbaImage};

    use crate::to_wide_null;
    use crate::util::{
        bgra_top_down_to_rgba_opaque, build_cf_dib_24bpp, checked_rgba_byte_len, dib_24bpp_stride,
        encode_utf16le_null_bytes, format_quoted_exe_path, is_snap_worthy_window_rect,
        modifiers_to_win32_flags, normalize_line_breaks, scale_to_pixels_per_meter,
        should_skip_window_class, split_scroll_deltas, tint_white_on_black_bgra_to_rgba,
        BITMAPINFOHEADER_SIZE, WIN32_MOD_ALT, WIN32_MOD_CONTROL, WIN32_MOD_NOREPEAT,
        WIN32_MOD_SHIFT, WIN32_MOD_WIN,
    };

    #[test]
    fn to_wide_null_encodes_ascii_cjk_and_surrogate_pairs() {
        assert_eq!(to_wide_null(""), vec![0]);
        assert_eq!(
            to_wide_null("MiniShot"),
            vec![
                b'M' as u16,
                b'i' as u16,
                b'n' as u16,
                b'i' as u16,
                b'S' as u16,
                b'h' as u16,
                b'o' as u16,
                b't' as u16,
                0
            ]
        );
        // CJK + supplementary emoji (surrogate pair)
        let wide = to_wide_null("截图📷");
        assert_eq!(*wide.last().unwrap(), 0);
        assert_eq!(
            String::from_utf16(&wide[..wide.len() - 1]).unwrap(),
            "截图📷"
        );
        assert_eq!(wide.len(), 2 + 2 + 1);
    }

    #[test]
    fn encode_utf16le_null_bytes_round_trips() {
        let bytes = encode_utf16le_null_bytes("#FF3B30").unwrap();
        assert_eq!(bytes.len(), 8 * 2);
        assert_eq!(&bytes[bytes.len() - 2..], &[0, 0]);
        let (pairs, rem) = bytes.as_chunks::<2>();
        assert!(rem.is_empty());
        let units: Vec<u16> = pairs
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(
            String::from_utf16(&units[..units.len() - 1]).unwrap(),
            "#FF3B30"
        );
    }

    #[test]
    fn modifiers_to_win32_flags_maps_all_bits_and_norepeat() {
        assert_eq!(
            modifiers_to_win32_flags(Modifiers::NONE),
            WIN32_MOD_NOREPEAT
        );
        assert_eq!(
            modifiers_to_win32_flags(Modifiers::CTRL.union(Modifiers::SHIFT)),
            WIN32_MOD_CONTROL | WIN32_MOD_SHIFT | WIN32_MOD_NOREPEAT
        );
        let all = Modifiers::ALT
            .union(Modifiers::CTRL)
            .union(Modifiers::SHIFT)
            .union(Modifiers::WIN);
        assert_eq!(
            modifiers_to_win32_flags(all),
            WIN32_MOD_ALT
                | WIN32_MOD_CONTROL
                | WIN32_MOD_SHIFT
                | WIN32_MOD_WIN
                | WIN32_MOD_NOREPEAT
        );
    }

    #[test]
    fn bgra_top_down_to_rgba_opaque_swaps_channels_and_forces_alpha_255() {
        // 2x1 BGRA where GDI left alpha=0 on first pixel and 128 on second.
        let bgra = [10u8, 20, 30, 0, 200, 150, 100, 128];
        let img = bgra_top_down_to_rgba_opaque(2, 1, &bgra).unwrap();
        assert_eq!(img.width(), 2);
        assert_eq!(img.height(), 1);
        assert_eq!(img.pixel(0, 0), Some(RgbaColor::rgba(30, 20, 10, 255)));
        assert_eq!(img.pixel(1, 0), Some(RgbaColor::rgba(100, 150, 200, 255)));
    }

    #[test]
    fn bgra_conversion_rejects_zero_overflow_and_short_buffers() {
        assert!(checked_rgba_byte_len(0, 10).is_err());
        assert!(checked_rgba_byte_len(10, 0).is_err());
        assert!(checked_rgba_byte_len(u32::MAX, u32::MAX).is_err());
        assert!(bgra_top_down_to_rgba_opaque(2, 2, &[0u8; 12]).is_err());
    }

    #[test]
    fn dib_24bpp_stride_aligns_to_4_bytes() {
        assert_eq!(dib_24bpp_stride(1).unwrap(), 4); // 3 -> 4
        assert_eq!(dib_24bpp_stride(2).unwrap(), 8); // 6 -> 8
        assert_eq!(dib_24bpp_stride(3).unwrap(), 12); // 9 -> 12
        assert_eq!(dib_24bpp_stride(4).unwrap(), 12); // 12 -> 12
        assert_eq!(dib_24bpp_stride(5).unwrap(), 16); // 15 -> 16
    }

    #[test]
    fn build_cf_dib_24bpp_writes_bottom_up_padded_bgr_and_dpi_header() {
        // 3x2 image so 3 * 3 = 9 bytes -> stride 12 bytes (3 zero padding bytes per row).
        let mut img = RgbaImage::solid(3, 2, RgbaColor::BLACK);
        // Top row (y = 0)
        img.set_pixel(0, 0, RgbaColor::rgb(255, 0, 0)); // red
        img.set_pixel(1, 0, RgbaColor::rgb(0, 255, 0)); // green
        img.set_pixel(2, 0, RgbaColor::rgb(0, 0, 255)); // blue
                                                        // Bottom row (y = 1): test alpha compositing over white (50% black -> ~128 gray)
        img.set_pixel(0, 1, RgbaColor::rgba(0, 0, 0, 0)); // transparent -> white
        img.set_pixel(1, 1, RgbaColor::rgba(0, 0, 0, 128)); // half black over white -> 127
        img.set_pixel(2, 1, RgbaColor::rgb(10, 20, 30));

        let dib = build_cf_dib_24bpp(&img, 2.0).unwrap();
        assert_eq!(dib.len(), BITMAPINFOHEADER_SIZE + 12 * 2);

        // Verify BITMAPINFOHEADER fields.
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[12..14].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 24);
        assert_eq!(u32::from_le_bytes(dib[16..20].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 24);
        let expected_ppm = scale_to_pixels_per_meter(2.0);
        assert_eq!(expected_ppm, 7559); // 192 DPI / 0.0254 m/in
        assert_eq!(
            i32::from_le_bytes(dib[24..28].try_into().unwrap()),
            expected_ppm
        );
        assert_eq!(
            i32::from_le_bytes(dib[28..32].try_into().unwrap()),
            expected_ppm
        );

        let pixels = &dib[BITMAPINFOHEADER_SIZE..];
        // DIB row 0 corresponds to image bottom row (y = 1), BGR order + 3 padding bytes.
        assert_eq!(&pixels[0..3], &[255, 255, 255]); // transparent -> white
        assert_eq!(&pixels[3..6], &[127, 127, 127]); // 50% black over white
        assert_eq!(&pixels[6..9], &[30, 20, 10]); // (10,20,30) in BGR
        assert_eq!(&pixels[9..12], &[0, 0, 0]); // 4-byte padding

        // DIB row 1 corresponds to image top row (y = 0), BGR order + 3 padding bytes.
        assert_eq!(&pixels[12..15], &[0, 0, 255]); // red in BGR
        assert_eq!(&pixels[15..18], &[0, 255, 0]); // green in BGR
        assert_eq!(&pixels[18..21], &[255, 0, 0]); // blue in BGR
        assert_eq!(&pixels[21..24], &[0, 0, 0]); // 4-byte padding
    }

    #[test]
    fn tint_white_on_black_preserves_antialiased_coverage_and_color() {
        // 3x1 pixels: black (0% coverage), 50% gray, pure white (100% coverage)
        let bgra = [0u8, 0, 0, 0, 128, 128, 128, 0, 255, 255, 255, 0];
        let color = RgbaColor::rgba(255, 59, 48, 255);
        let out = tint_white_on_black_bgra_to_rgba(3, 1, &bgra, color).unwrap();
        assert_eq!(out.pixel(0, 0), Some(RgbaColor::rgba(0, 0, 0, 0)));
        assert_eq!(out.pixel(1, 0), Some(RgbaColor::rgba(255, 59, 48, 128)));
        assert_eq!(out.pixel(2, 0), Some(RgbaColor::rgba(255, 59, 48, 255)));

        // Semi-transparent requested color scales alpha proportionally.
        let half = RgbaColor::rgba(0, 122, 255, 128);
        let out_half = tint_white_on_black_bgra_to_rgba(3, 1, &bgra, half).unwrap();
        assert_eq!(
            out_half.pixel(2, 0),
            Some(RgbaColor::rgba(0, 122, 255, 128))
        );
        assert_eq!(out_half.pixel(1, 0), Some(RgbaColor::rgba(0, 122, 255, 64)));
    }

    #[test]
    fn split_scroll_deltas_preserves_exact_sum_for_positive_and_negative() {
        let neg = split_scroll_deltas(-720, 6);
        assert_eq!(neg, vec![-120, -120, -120, -120, -120, -120]);

        let uneven_neg = split_scroll_deltas(-100, 6);
        assert_eq!(uneven_neg.len(), 6);
        assert_eq!(uneven_neg.iter().sum::<i32>(), -100);
        assert_eq!(uneven_neg, vec![-17, -17, -17, -17, -16, -16]);

        let uneven_pos = split_scroll_deltas(5, 6);
        assert_eq!(uneven_pos.iter().sum::<i32>(), 5);
        assert_eq!(uneven_pos, vec![1, 1, 1, 1, 1]);

        assert!(split_scroll_deltas(0, 6).is_empty());
        assert!(split_scroll_deltas(-120, 0).is_empty());
    }

    #[test]
    fn format_quoted_exe_path_and_window_filters() {
        assert_eq!(
            format_quoted_exe_path(r"C:\Program Files\MiniShot\MiniShot.exe"),
            r#""C:\Program Files\MiniShot\MiniShot.exe""#
        );
        assert_eq!(
            format_quoted_exe_path(r#""C:\MiniShot.exe""#),
            r#""C:\MiniShot.exe""#
        );
        assert_eq!(normalize_line_breaks("a\r\nb\rc\n"), "a\nb\nc\n");

        assert!(should_skip_window_class("Shell_TrayWnd"));
        assert!(should_skip_window_class("Progman"));
        assert!(should_skip_window_class("WorkerW"));
        assert!(!should_skip_window_class("Chrome_WidgetWin_1"));
        assert!(!should_skip_window_class("ApplicationFrameWindow"));

        assert!(!is_snap_worthy_window_rect(RectI::new(0, 0, 20, 20)));
        assert!(!is_snap_worthy_window_rect(RectI::new(0, 0, 20, 100)));
        assert!(is_snap_worthy_window_rect(RectI::new(0, 0, 21, 21)));
    }

    #[test]
    fn chunked_scroll_respects_stop_flag_before_and_during_scroll() {
        use std::sync::atomic::{AtomicBool, Ordering};

        use crate::util::{run_chunked_scroll_with, sleep_cancellable};

        // 1. Pre-set stop_flag prevents cursor move and all wheel events.
        let preset_stop = AtomicBool::new(true);
        let mut moves = Vec::new();
        let mut wheels = Vec::new();
        let completed = run_chunked_scroll_with(
            100,
            200,
            -720,
            6,
            12,
            120,
            &preset_stop,
            |x, y| moves.push((x, y)),
            |d| wheels.push(d),
            |_, _| panic!("should not sleep when pre-stopped"),
        );
        assert!(!completed);
        assert!(moves.is_empty());
        assert!(wheels.is_empty());

        // 2. Flipping stop_flag after 2 chunks aborts remaining chunks and skips post-delay.
        let mid_stop = AtomicBool::new(false);
        let mut mid_moves = Vec::new();
        let mut mid_wheels = Vec::new();
        let mut sleeps = Vec::new();
        let completed = run_chunked_scroll_with(
            300,
            400,
            -720,
            6,
            12,
            120,
            &mid_stop,
            |x, y| mid_moves.push((x, y)),
            |d| {
                mid_wheels.push(d);
                if mid_wheels.len() == 2 {
                    mid_stop.store(true, Ordering::SeqCst);
                }
            },
            |ms, flag| {
                sleeps.push(ms);
                !flag.load(Ordering::SeqCst)
            },
        );
        assert!(!completed);
        assert_eq!(mid_moves, vec![(300, 400)]);
        assert_eq!(mid_wheels, vec![-120, -120]);
        assert_eq!(sleeps, vec![12, 12]);

        // 3. Uncancelled scroll emits all chunks and post-delay.
        let run_stop = AtomicBool::new(false);
        let mut all_wheels = Vec::new();
        let mut all_sleeps = Vec::new();
        let completed = run_chunked_scroll_with(
            10,
            20,
            -360,
            3,
            12,
            120,
            &run_stop,
            |_, _| {},
            |d| all_wheels.push(d),
            |ms, _| {
                all_sleeps.push(ms);
                true
            },
        );
        assert!(completed);
        assert_eq!(all_wheels, vec![-120, -120, -120]);
        assert_eq!(all_sleeps, vec![12, 12, 12, 120]);

        // 4. sleep_cancellable returns false immediately when already stopped.
        assert!(!sleep_cancellable(5000, &preset_stop));
        assert!(sleep_cancellable(0, &run_stop));
    }
}
