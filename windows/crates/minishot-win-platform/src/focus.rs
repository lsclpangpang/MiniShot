//! Foreground window save/restore so focus returns to the user's app after capture or before scroll.

use windows_sys::Win32::Foundation::HWND;

#[derive(Debug, Clone, Copy)]
pub struct SavedFocus(pub HWND);

/// Captures the current foreground window (`GetForegroundWindow`).
pub fn save_foreground() -> SavedFocus {
    todo!("Stage 2 minishot-win-platform: implement save_foreground")
}

/// Restores focus to `saved` if it is still a valid window belonging to another process.
pub fn restore_foreground(saved: SavedFocus) {
    let _ = saved;
    todo!("Stage 2 minishot-win-platform: implement restore_foreground")
}
