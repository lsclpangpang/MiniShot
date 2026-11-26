//! System tray icon (`Shell_NotifyIconW`) and context menu matching macOS `AppDelegate`.

use minishot_core::Settings;
use windows_sys::Win32::Foundation::HWND;

#[allow(dead_code)]
pub const WM_TRAY_ICON: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 1;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Capture,
    ScrollCapture,
    Settings,
    Quit,
}

#[allow(dead_code)]
pub struct TrayIcon {
    hwnd: HWND,
    id: u32,
    installed: bool,
}

#[allow(dead_code)]
impl TrayIcon {
    pub fn install(hwnd: HWND) -> Option<Self> {
        let _ = hwnd;
        todo!("Stage 2 minishot-app: implement TrayIcon::install")
    }

    /// Displays the context menu at cursor position and returns the chosen action, if any.
    pub fn show_context_menu(&self, settings: &Settings) -> Option<TrayAction> {
        let _ = settings;
        todo!("Stage 2 minishot-app: implement TrayIcon::show_context_menu")
    }

    pub fn remove(&mut self) {
        let _ = (self.hwnd, self.id, self.installed);
        // Stage 2 minishot-app: Shell_NotifyIconW(NIM_DELETE, ...)
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}
