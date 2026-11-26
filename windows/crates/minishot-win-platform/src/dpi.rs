//! Per-Monitor-V2 DPI awareness and multi-monitor physical geometry enumeration.

use minishot_canvas::MonitorInfo;
use windows_sys::Win32::Foundation::HWND;

use crate::PlatformError;

/// Enables `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` programmatically (in addition to `app.manifest`).
pub fn enable_per_monitor_dpi_awareness() {
    todo!("Stage 2 minishot-win-platform: implement enable_per_monitor_dpi_awareness")
}

/// Enumerates all active monitors with physical pixel bounds, work areas, and scale (`dpi / 96.0`).
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    todo!("Stage 2 minishot-win-platform: implement enumerate_monitors")
}

/// Returns the display scale factor (`dpi / 96.0`) for `hwnd`.
pub fn monitor_scale_for_hwnd(hwnd: HWND) -> f32 {
    let _ = hwnd;
    todo!("Stage 2 minishot-win-platform: implement monitor_scale_for_hwnd")
}

/// Returns the current cursor position in virtual-desktop physical pixels.
pub fn cursor_position_px() -> Option<minishot_core::PointI> {
    todo!("Stage 2 minishot-win-platform: implement cursor_position_px")
}
