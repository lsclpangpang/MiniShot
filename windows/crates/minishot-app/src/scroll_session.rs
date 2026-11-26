//! Scrolling capture session UI & background capture loop:
//! click-through red dashed `BorderWindow`, floating `ScrollPanel` (live preview, pixel counter,
//! warnings, Done/Cancel), global `Esc` hotkey, and manual/auto scroll workers.

use minishot_canvas::MonitorInfo;
use minishot_core::{RectI, RgbaImage, ScrollMode};
use windows_sys::Win32::Foundation::HWND;

#[allow(dead_code)]
pub struct ScrollResult {
    pub image: RgbaImage,
    pub scale: f32,
}

#[allow(dead_code)]
pub struct ScrollSessionHost {
    border_hwnd: HWND,
    panel_hwnd: HWND,
}

#[allow(dead_code)]
impl ScrollSessionHost {
    pub fn start(
        owner_hwnd: HWND,
        monitor: MonitorInfo,
        selection_px: RectI,
        mode: ScrollMode,
        on_finish: Box<dyn FnOnce(Option<ScrollResult>)>,
    ) -> Result<Self, minishot_win_platform::PlatformError> {
        let _ = (owner_hwnd, monitor, selection_px, mode, on_finish);
        todo!("Stage 2 minishot-app: implement ScrollSessionHost::start")
    }

    pub fn finish(&mut self, cancelled: bool) {
        let _ = (cancelled, self.border_hwnd, self.panel_hwnd);
        todo!("Stage 2 minishot-app: implement ScrollSessionHost::finish")
    }
}
