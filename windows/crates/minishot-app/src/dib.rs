//! Double-buffered 32-bit top-down BGRA Win32 DIBSection surface for flicker-free GDI blitting
//! (`BitBlt`) and per-pixel alpha layered windows (`UpdateLayeredWindow`) from `tiny_skia::Pixmap`
//! and `RgbaImage` frames.

use std::mem::size_of;
use std::ptr;

use minishot_core::{PointI, RectI, RgbaImage};
use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::common::{
    premultiplied_rgba_to_bgra_into, rgba_to_bgra_into, rgba_to_bgra_rect_into,
    rgba_to_premultiplied_bgra_into,
};

pub struct DibSurface {
    width: u32,
    height: u32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u8,
}

impl DibSurface {
    /// Creates a new top-down 32-bit BGRA DIBSection backed by a compatible memory DC.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let width_i32 = i32::try_from(width).ok()?;
        let height_i32 = i32::try_from(height).ok()?;
        let _byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;

        unsafe {
            let mem_dc = CreateCompatibleDC(ptr::null_mut());
            if mem_dc.is_null() {
                return None;
            }

            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width_i32,
                // Negative height specifies a top-down DIB (origin at upper-left corner).
                biHeight: -height_i32,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };

            let mut raw_bits: *mut core::ffi::c_void = ptr::null_mut();
            let bitmap = CreateDIBSection(
                mem_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut raw_bits,
                ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || raw_bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap as HGDIOBJ);
                }
                DeleteDC(mem_dc);
                return None;
            }

            let old_bitmap = SelectObject(mem_dc, bitmap as HGDIOBJ);
            if old_bitmap.is_null() {
                DeleteObject(bitmap as HGDIOBJ);
                DeleteDC(mem_dc);
                return None;
            }

            Some(Self {
                width,
                height,
                mem_dc,
                bitmap,
                old_bitmap,
                bits: raw_bits as *mut u8,
            })
        }
    }

    /// Resizes the backing DIBSection only when the requested dimensions differ.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        if width == self.width && height == self.height {
            return true;
        }
        if let Some(replacement) = Self::new(width, height) {
            *self = replacement;
            true
        } else {
            false
        }
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    #[allow(dead_code)]
    pub const fn mem_dc(&self) -> HDC {
        self.mem_dc
    }

    fn buffer_mut(&mut self) -> &mut [u8] {
        let byte_len = (self.width as usize) * (self.height as usize) * 4;
        // SAFETY: `CreateDIBSection` allocated `width * height * 4` contiguous writable bytes
        // that remain valid until `self.bitmap` is deleted in `Drop`.
        unsafe { std::slice::from_raw_parts_mut(self.bits, byte_len) }
    }

    /// Uploads a premultiplied RGBA `tiny_skia::Pixmap` into the premultiplied BGRA DIB buffer.
    pub fn copy_from_pixmap(&mut self, pixmap: &Pixmap) {
        if (pixmap.width() != self.width || pixmap.height() != self.height)
            && !self.resize(pixmap.width(), pixmap.height())
        {
            return;
        }
        premultiplied_rgba_to_bgra_into(pixmap.data(), self.buffer_mut());
    }

    /// Uploads only `rect` from a premultiplied RGBA `tiny_skia::Pixmap` into the premultiplied
    /// BGRA DIB buffer, falling back to a full upload if surface dimensions changed.
    pub fn copy_rect_from_pixmap(&mut self, pixmap: &Pixmap, rect: RectI) {
        if pixmap.width() != self.width || pixmap.height() != self.height {
            self.copy_from_pixmap(pixmap);
            return;
        }
        let w = self.width;
        let h = self.height;
        rgba_to_bgra_rect_into(pixmap.data(), self.buffer_mut(), w, h, rect);
    }

    /// Uploads an unpremultiplied `RgbaImage` into the BGRA DIB buffer for `BitBlt`.
    pub fn copy_from_rgba(&mut self, image: &RgbaImage) {
        if (image.width() != self.width || image.height() != self.height)
            && !self.resize(image.width(), image.height())
        {
            return;
        }
        rgba_to_bgra_into(image.data(), self.buffer_mut());
    }

    /// Uploads an unpremultiplied `RgbaImage` as premultiplied BGRA for `UpdateLayeredWindow`.
    #[allow(dead_code)]
    pub fn copy_from_rgba_premultiplied(&mut self, image: &RgbaImage) {
        if (image.width() != self.width || image.height() != self.height)
            && !self.resize(image.width(), image.height())
        {
            return;
        }
        rgba_to_premultiplied_bgra_into(image.data(), self.buffer_mut());
    }

    /// Blits the entire DIB surface to destination `hdc` at `(dst_x, dst_y)`.
    pub fn blit_to(&self, hdc: HDC, dst_x: i32, dst_y: i32) {
        unsafe {
            BitBlt(
                hdc,
                dst_x,
                dst_y,
                self.width as i32,
                self.height as i32,
                self.mem_dc,
                0,
                0,
                SRCCOPY,
            );
        }
    }

    /// Blits a sub-rectangle `src_rect` of the DIB surface to destination `hdc` at `dst_origin`.
    pub fn blit_subrect_to(&self, hdc: HDC, dst_origin: PointI, src_rect: RectI) {
        if src_rect.is_empty() {
            return;
        }
        unsafe {
            BitBlt(
                hdc,
                dst_origin.x,
                dst_origin.y,
                src_rect.width,
                src_rect.height,
                self.mem_dc,
                src_rect.x,
                src_rect.y,
                SRCCOPY,
            );
        }
    }

    /// Presents this premultiplied BGRA DIB onto a `WS_EX_LAYERED` window via `UpdateLayeredWindow`.
    pub fn update_layered_window(&self, hwnd: HWND, pos_x: i32, pos_y: i32) -> bool {
        let dst_pt = POINT { x: pos_x, y: pos_y };
        let src_pt = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: self.width as i32,
            cy: self.height as i32,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                ptr::null_mut(),
                &dst_pt,
                &size,
                self.mem_dc,
                &src_pt,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_null() {
                if !self.old_bitmap.is_null() {
                    SelectObject(self.mem_dc, self.old_bitmap);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap as HGDIOBJ);
                }
                DeleteDC(self.mem_dc);
            } else if !self.bitmap.is_null() {
                DeleteObject(self.bitmap as HGDIOBJ);
            }
        }
        self.mem_dc = ptr::null_mut();
        self.bitmap = ptr::null_mut();
        self.old_bitmap = ptr::null_mut();
        self.bits = ptr::null_mut();
    }
}
