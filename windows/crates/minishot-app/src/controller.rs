//! Top-level application lifecycle, hidden message window, hotkey dispatch,
//! and capture → overlay / scroll → editor / export orchestration.

use minishot_core::{ExportAction, RgbaImage, Settings};
use minishot_win_platform::focus::SavedFocus;
use minishot_win_platform::single_instance::SingleInstanceGuard;
use windows_sys::Win32::Foundation::HWND;

use crate::editor_window::EditorWindowHost;
use crate::overlay_window::OverlayHost;
use crate::scroll_session::ScrollSessionHost;
use crate::settings_window::SettingsWindowHost;
use crate::tray::TrayIcon;

/// Entrypoint invoked from `main()` on Windows.
pub fn run_app() {
    todo!("Stage 2 minishot-app: implement controller::run_app")
}

#[allow(dead_code)]
pub struct AppController {
    pub message_hwnd: HWND,
    pub settings: Settings,
    pub tray: Option<TrayIcon>,
    pub overlay: Option<OverlayHost>,
    pub scroll_session: Option<ScrollSessionHost>,
    pub editors: Vec<EditorWindowHost>,
    pub settings_window: Option<SettingsWindowHost>,
    pub previous_focus: Option<SavedFocus>,
    pub single_instance: Option<SingleInstanceGuard>,
}

#[allow(dead_code)]
impl AppController {
    pub fn is_busy(&self) -> bool {
        self.overlay.is_some() || self.scroll_session.is_some()
    }

    pub fn start_capture(&mut self, scroll: bool, delay_ms: u64) {
        let _ = (scroll, delay_ms);
        todo!("Stage 2 minishot-app: implement AppController::start_capture")
    }

    pub fn export_image(&self, image: &RgbaImage, scale: f32, action: ExportAction) {
        let _ = (image, scale, action);
        todo!("Stage 2 minishot-app: implement AppController::export_image")
    }

    pub fn register_hotkeys(&self) {
        todo!("Stage 2 minishot-app: implement AppController::register_hotkeys")
    }

    pub fn suspend_hotkeys(&self) {
        todo!("Stage 2 minishot-app: implement AppController::suspend_hotkeys")
    }

    pub fn open_settings(&mut self) {
        todo!("Stage 2 minishot-app: implement AppController::open_settings")
    }
}
