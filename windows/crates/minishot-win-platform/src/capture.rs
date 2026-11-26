//! Multi-monitor screen freeze and repeated region capture via Win32 GDI `BitBlt` (`SRCCOPY | CAPTUREBLT`).

use minishot_canvas::FrozenMonitor;
use minishot_core::{RectI, RgbaImage};
use windows_sys::Win32::Foundation::HWND;

use crate::PlatformError;

/// Captures every monitor at full native physical resolution (`SRCCOPY | CAPTUREBLT` so layered
/// menus, tooltips, and popups are frozen just like macOS MiniShot).
pub fn freeze_all_monitors() -> Result<Vec<FrozenMonitor>, PlatformError> {
    todo!("Stage 2 minishot-win-platform: implement freeze_all_monitors")
}

/// Captures a single virtual-desktop physical pixel rectangle into an `RgbaImage`.
pub fn capture_screen_rect(rect_px: RectI) -> Result<RgbaImage, PlatformError> {
    let _ = rect_px;
    todo!("Stage 2 minishot-win-platform: implement capture_screen_rect")
}

/// Excludes `hwnd` from screen capture (`SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`).
/// Returns `true` if supported and applied (Windows 10 2004+).
pub fn exclude_window_from_capture(hwnd: HWND) -> bool {
    let _ = hwnd;
    todo!("Stage 2 minishot-win-platform: implement exclude_window_from_capture")
}

/// Reusable grabber for repeated capture of a fixed physical rectangle during scrolling capture.
pub struct RegionGrabber {
    rect_px: RectI,
}

impl RegionGrabber {
    pub fn new(rect_px: RectI) -> Result<Self, PlatformError> {
        if rect_px.is_empty() {
            return Err(PlatformError::Capture(
                "capture region must be non-empty".to_string(),
            ));
        }
        Ok(Self { rect_px })
    }

    pub const fn rect_px(&self) -> RectI {
        self.rect_px
    }

    pub fn capture(&self) -> Result<RgbaImage, PlatformError> {
        capture_screen_rect(self.rect_px)
    }
}
