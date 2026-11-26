//! Windows clipboard integration (`CF_DIB` + registered `"PNG"` + `CF_UNICODETEXT`).

use minishot_core::RgbaImage;
use windows_sys::Win32::System::DataExchange::{
    EmptyClipboard, RegisterClipboardFormatW, SetClipboardData,
};

use crate::raii::{last_win32_error, ClipboardGuard, OwnedGlobal};
use crate::util::{build_cf_dib_24bpp, encode_utf16le_null_bytes};
use crate::{to_wide_null, PlatformError};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;

fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), PlatformError> {
    let global = OwnedGlobal::from_bytes(bytes)?;
    // SAFETY: Clipboard is currently open and emptied; on success Windows takes ownership of the
    // HGLOBAL handle, so we disarm `global` to avoid double-freeing it.
    let result = unsafe { SetClipboardData(format, global.raw()) };
    if result.is_null() {
        // `global` drops here and calls `GlobalFree`.
        return Err(last_win32_error("SetClipboardData"));
    }
    global.disarm();
    Ok(())
}

/// Copies `image` to the Windows clipboard in both standard DIB (`CF_DIB`) and `"PNG"` formats
/// so pasting works reliably across browsers, Office, WeChat, QQ, Figma, and native apps.
pub fn copy_image(image: &RgbaImage, scale: f32) -> Result<(), PlatformError> {
    // Encode payloads before acquiring the global clipboard lock to keep hold time minimal.
    let dib_bytes = build_cf_dib_24bpp(image, scale)?;
    let png_bytes = minishot_core::exporter::encode_png(image, scale)?;

    let png_name = to_wide_null("PNG");
    // SAFETY: `png_name` is a NUL-terminated UTF-16 string.
    let png_format = unsafe { RegisterClipboardFormatW(png_name.as_ptr()) };

    let _clipboard = ClipboardGuard::open()?;
    // SAFETY: Clipboard is open and owned by this call.
    if unsafe { EmptyClipboard() } == 0 {
        return Err(last_win32_error("EmptyClipboard"));
    }

    set_clipboard_bytes(CF_DIB, &dib_bytes)?;
    if png_format != 0 {
        set_clipboard_bytes(png_format, &png_bytes)?;
    }

    Ok(())
}

/// Copies UTF-16 text (`CF_UNICODETEXT`) to the Windows clipboard (e.g., `#RRGGBB` hex color).
pub fn copy_text(text: &str) -> Result<(), PlatformError> {
    let utf16_bytes = encode_utf16le_null_bytes(text)?;

    let _clipboard = ClipboardGuard::open()?;
    // SAFETY: Clipboard is open and owned by this call.
    if unsafe { EmptyClipboard() } == 0 {
        return Err(last_win32_error("EmptyClipboard"));
    }

    set_clipboard_bytes(CF_UNICODETEXT, &utf16_bytes)
}
