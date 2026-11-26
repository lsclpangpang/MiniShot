//! Double-buffered 32-bit top-down BGRA Win32 DIBSection surface for flicker-free GDI blitting
//! of `tiny-skia::Pixmap` and `RgbaImage` frames.

use minishot_core::RgbaImage;
use tiny_skia::Pixmap;
use windows_sys::Win32::Graphics::Gdi::{HBITMAP, HDC};

#[allow(dead_code)]
pub struct DibSurface {
    width: u32,
    height: u32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
}

#[allow(dead_code)]
impl DibSurface {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let _ = (width, height);
        todo!("Stage 2 minishot-app: implement DibSurface::new")
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Uploads a premultiplied RGBA `tiny_skia::Pixmap` into the BGRA DIB buffer.
    pub fn copy_from_pixmap(&mut self, pixmap: &Pixmap) {
        let _ = pixmap;
        todo!("Stage 2 minishot-app: implement DibSurface::copy_from_pixmap")
    }

    /// Uploads an unpremultiplied `RgbaImage` into the BGRA DIB buffer.
    pub fn copy_from_rgba(&mut self, image: &RgbaImage) {
        let _ = image;
        todo!("Stage 2 minishot-app: implement DibSurface::copy_from_rgba")
    }

    /// Blits the DIB surface to destination `hdc` at `(dst_x, dst_y)`.
    pub fn blit_to(&self, hdc: HDC, dst_x: i32, dst_y: i32) {
        let _ = (hdc, dst_x, dst_y);
        todo!("Stage 2 minishot-app: implement DibSurface::blit_to")
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        let _ = (self.mem_dc, self.bitmap, self.bits);
        // Stage 2 minishot-app: DeleteObject(bitmap) & DeleteDC(mem_dc)
    }
}
