//! Foreground window save/restore so focus returns to the user's app after capture or before scroll.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
};

#[derive(Debug, Clone, Copy)]
pub struct SavedFocus(pub HWND);

/// Captures the current foreground window (`GetForegroundWindow`).
pub fn save_foreground() -> SavedFocus {
    // SAFETY: `GetForegroundWindow` returns the current foreground HWND or NULL.
    SavedFocus(unsafe { GetForegroundWindow() })
}

/// Restores focus to `saved` if it is still a valid window belonging to another process.
pub fn restore_foreground(saved: SavedFocus) {
    if saved.0.is_null() {
        return;
    }
    // SAFETY: Validates handle liveness and checks owner PID before calling `SetForegroundWindow`.
    unsafe {
        if IsWindow(saved.0) == 0 {
            return;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(saved.0, &mut pid);
        if pid == 0 || pid == GetCurrentProcessId() {
            return;
        }
        let _ = SetForegroundWindow(saved.0);
    }
}
