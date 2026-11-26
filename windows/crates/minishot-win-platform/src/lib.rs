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
