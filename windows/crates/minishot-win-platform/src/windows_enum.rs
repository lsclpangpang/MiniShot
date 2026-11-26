//! Visible top-level window enumeration in Z-order for hover window snapping.

use minishot_canvas::WindowRect;

/// Enumerates visible, non-minimized, non-cloaked top-level windows (excluding our own PID and
/// tiny windows <= 20x20 px) in front-to-back Z-order using `DWMWA_EXTENDED_FRAME_BOUNDS`.
pub fn visible_windows_excluding_self() -> Vec<WindowRect> {
    todo!("Stage 2 minishot-win-platform: implement visible_windows_excluding_self")
}
