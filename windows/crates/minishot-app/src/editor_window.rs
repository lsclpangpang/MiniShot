//! Scrollable standalone editor window for stitched long screenshots, sharing `CanvasState`
//! and `ToolbarModel` with the fullscreen overlay.

use minishot_core::{ExportAction, RgbaImage};
use windows_sys::Win32::Foundation::HWND;

#[allow(dead_code)]
pub struct EditorWindowHost {
    hwnd: HWND,
}

#[allow(dead_code)]
impl EditorWindowHost {
    pub fn open(
        image: RgbaImage,
        scale: f32,
        on_export: Box<dyn Fn(RgbaImage, f32, ExportAction)>,
        on_close: Box<dyn FnOnce(HWND)>,
    ) -> Option<Self> {
        let _ = (image, scale, on_export, on_close);
        todo!("Stage 2 minishot-app: implement EditorWindowHost::open")
    }

    pub const fn hwnd(&self) -> HWND {
        self.hwnd
    }
}
