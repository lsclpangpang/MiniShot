//! Multi-monitor screen freeze and repeated region capture via Win32 GDI `BitBlt` (`SRCCOPY | CAPTUREBLT`).

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

use minishot_canvas::FrozenMonitor;
use minishot_core::{RectI, RgbaImage};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateDIBSection, GdiFlush, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
    DIB_RGB_COLORS, RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
};

use crate::dpi::enumerate_monitors;
use crate::raii::{last_win32_error, MemoryDc, OwnedBitmap, ScreenDc, SelectedObject};
use crate::util::{bgra_top_down_to_rgba_opaque, checked_rgba_byte_len};
use crate::PlatformError;

fn capture_rect_from_dc(screen_dc: &ScreenDc, rect_px: RectI) -> Result<RgbaImage, PlatformError> {
    if rect_px.is_empty() {
        return Err(PlatformError::Capture(
            "capture rectangle must be non-empty".to_string(),
        ));
    }

    let width = rect_px.width as u32;
    let height = rect_px.height as u32;
    let byte_len = checked_rgba_byte_len(width, height)?;

    let mem_dc = MemoryDc::compatible_with(screen_dc.raw())?;

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: rect_px.width,
            biHeight: -rect_px.height, // Negative height => top-down DIB matching RgbaImage
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }],
    };

    let mut bits_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: `mem_dc` is valid, `bmi` describes a top-down 32bpp DIB, and `bits_ptr` receives
    // the backing pixel memory owned by the returned HBITMAP.
    let raw_bitmap = unsafe {
        CreateDIBSection(
            mem_dc.raw(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits_ptr,
            ptr::null_mut(),
            0,
        )
    };
    let bitmap = OwnedBitmap::from_raw(raw_bitmap, "CreateDIBSection")?;
    if bits_ptr.is_null() {
        return Err(PlatformError::Capture(
            "CreateDIBSection succeeded with null pixel pointer".to_string(),
        ));
    }

    let _selected = SelectedObject::select_bitmap(&mem_dc, &bitmap)?;

    // SAFETY: Copies physical pixels from the virtual screen DC into the top-down DIB.
    // `CAPTUREBLT` includes layered windows, tooltips, context menus, and popups.
    let blt_ok = unsafe {
        BitBlt(
            mem_dc.raw(),
            0,
            0,
            rect_px.width,
            rect_px.height,
            screen_dc.raw(),
            rect_px.x,
            rect_px.y,
            SRCCOPY | CAPTUREBLT,
        )
    };
    if blt_ok == 0 {
        return Err(last_win32_error("BitBlt"));
    }

    // SAFETY: Flush any queued GDI commands before reading DIB memory directly.
    unsafe {
        GdiFlush();
    }

    // SAFETY: `CreateDIBSection` allocated `width * height * 4` bytes (verified non-overflowing
    // via `checked_rgba_byte_len`), and `bitmap` stays alive throughout this borrow.
    let bgra = unsafe { std::slice::from_raw_parts(bits_ptr.cast::<u8>(), byte_len) };
    bgra_top_down_to_rgba_opaque(width, height, bgra)
}

/// Captures every monitor at full native physical resolution (`SRCCOPY | CAPTUREBLT` so layered
/// menus, tooltips, and popups are frozen just like macOS MiniShot).
pub fn freeze_all_monitors() -> Result<Vec<FrozenMonitor>, PlatformError> {
    let monitors = enumerate_monitors()?;
    let screen_dc = ScreenDc::desktop()?;
    let mut frozen = Vec::with_capacity(monitors.len());
    for info in monitors {
        let image = capture_rect_from_dc(&screen_dc, info.bounds_px)?;
        frozen.push(FrozenMonitor { info, image });
    }
    Ok(frozen)
}

/// Captures a single virtual-desktop physical pixel rectangle into an `RgbaImage`.
pub fn capture_screen_rect(rect_px: RectI) -> Result<RgbaImage, PlatformError> {
    let screen_dc = ScreenDc::desktop()?;
    capture_rect_from_dc(&screen_dc, rect_px)
}

/// Excludes `hwnd` from screen capture (`SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`).
/// Returns `true` if supported and applied (Windows 10 2004+).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn exclude_window_from_capture(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: `hwnd` is non-null; Windows ignores/returns FALSE on unsupported OS builds.
    unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0 }
}

/// Reusable grabber for repeated capture of a fixed physical rectangle during scrolling capture.
pub struct RegionGrabber {
    rect_px: RectI,
}

impl RegionGrabber {
    pub fn new(rect_px: RectI) -> Result<Self, PlatformError> {
        if rect_px.is_empty() {
            return Err(PlatformError::Capture(
                "capture region must be non-empty".to_string(),
            ));
        }
        Ok(Self { rect_px })
    }

    pub const fn rect_px(&self) -> RectI {
        self.rect_px
    }

    pub fn capture(&self) -> Result<RgbaImage, PlatformError> {
        capture_screen_rect(self.rect_px)
    }
}
