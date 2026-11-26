//! Fullscreen borderless topmost per-monitor overlay windows hosting `OverlayState`,
//! DIB rendering, keyboard/mouse input, and native Win32 multiline `EDIT` box for IME text input.

use minishot_canvas::{OverlayMode, OverlayOutcome};
use windows_sys::Win32::Foundation::HWND;

#[allow(dead_code)]
pub struct OverlayHost {
    windows: Vec<HWND>,
}

#[allow(dead_code)]
impl OverlayHost {
    /// Launches fullscreen overlay windows for all monitors and invokes `on_finish` when done.
    pub fn start(
        owner_hwnd: HWND,
        mode: OverlayMode,
        on_finish: Box<dyn FnOnce(OverlayOutcome)>,
    ) -> Result<Self, minishot_win_platform::PlatformError> {
        let _ = (owner_hwnd, mode, on_finish);
        todo!("Stage 2 minishot-app: implement OverlayHost::start")
    }

    pub fn close(&mut self) {
        let _ = &mut self.windows;
        // Stage 2 minishot-app: destroy all overlay windows
    }
}
