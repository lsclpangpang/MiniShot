//! Global system hotkey registration via Win32 `RegisterHotKey` / `UnregisterHotKey`.

use minishot_core::{KeyCombo, Modifiers};
use windows_sys::Win32::Foundation::HWND;

use crate::PlatformError;

pub const HOTKEY_ID_CAPTURE: i32 = 1;
pub const HOTKEY_ID_SCROLL: i32 = 2;
pub const HOTKEY_ID_SCROLL_ESC: i32 = 90;

/// Converts `Modifiers` to Win32 `MOD_* | MOD_NOREPEAT` flags.
pub fn modifiers_to_win32(modifiers: Modifiers) -> u32 {
    let _ = modifiers;
    todo!("Stage 2 minishot-win-platform: implement modifiers_to_win32")
}

/// Registers a global hotkey on `hwnd`.
pub fn register_hotkey(hwnd: HWND, id: i32, combo: &KeyCombo) -> Result<(), PlatformError> {
    let _ = (hwnd, id, combo);
    todo!("Stage 2 minishot-win-platform: implement register_hotkey")
}

/// Unregisters a previously registered hotkey `id` on `hwnd` (no-op if not registered).
pub fn unregister_hotkey(hwnd: HWND, id: i32) {
    let _ = (hwnd, id);
    todo!("Stage 2 minishot-win-platform: implement unregister_hotkey")
}
