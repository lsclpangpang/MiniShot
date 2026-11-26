//! Windows clipboard integration (`CF_DIB` / `CF_DIBV5` + registered `"PNG"` + `CF_UNICODETEXT`).

use minishot_core::RgbaImage;

use crate::PlatformError;

/// Copies `image` to the Windows clipboard in both standard DIB (`CF_DIB`) and `"PNG"` formats
/// so pasting works reliably across browsers, Office, WeChat, QQ, Figma, and native apps.
pub fn copy_image(image: &RgbaImage, scale: f32) -> Result<(), PlatformError> {
    let _ = (image, scale);
    todo!("Stage 2 minishot-win-platform: implement clipboard::copy_image")
}

/// Copies UTF-16 text (`CF_UNICODETEXT`) to the Windows clipboard (e.g., `#RRGGBB` hex color).
pub fn copy_text(text: &str) -> Result<(), PlatformError> {
    let _ = text;
    todo!("Stage 2 minishot-win-platform: implement clipboard::copy_text")
}
