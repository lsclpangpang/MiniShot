//! Visible top-level window enumeration in Z-order for hover window snapping.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

use minishot_canvas::WindowRect;
use minishot_core::RectI;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, S_OK};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, LWA_ALPHA, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW,
};

use crate::util::{is_snap_worthy_window_rect, should_skip_window_class};

struct EnumContext {
    self_pid: u32,
    windows: Vec<WindowRect>,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if hwnd.is_null() || lparam == 0 {
        return 1;
    }

    let ctx = &mut *(lparam as *mut EnumContext);

    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == ctx.self_pid {
        return 1;
    }

    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW) != 0 {
        return 1;
    }

    if (ex_style & WS_EX_LAYERED) != 0 {
        let mut alpha: u8 = 255;
        let mut flags: u32 = 0;
        if GetLayeredWindowAttributes(hwnd, ptr::null_mut(), &mut alpha, &mut flags) != 0
            && (flags & LWA_ALPHA) != 0
            && alpha == 0
        {
            return 1;
        }
    }

    // Filter out cloaked UWP/suspended windows and windows on inactive virtual desktops.
    let mut cloaked: u32 = 0;
    let cloak_hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as u32,
        (&mut cloaked as *mut u32).cast::<c_void>(),
        size_of::<u32>() as u32,
    );
    if cloak_hr == S_OK && cloaked != 0 {
        return 1;
    }

    let mut class_buf = [0u16; 128];
    let class_len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
    if class_len > 0 {
        let len = (class_len as usize).min(class_buf.len());
        let class_name = String::from_utf16_lossy(&class_buf[..len]);
        if should_skip_window_class(&class_name) {
            return 1;
        }
    }

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let bounds_hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        (&mut rect as *mut RECT).cast::<c_void>(),
        size_of::<RECT>() as u32,
    );
    if bounds_hr != S_OK && GetWindowRect(hwnd, &mut rect) == 0 {
        return 1;
    }

    let bounds_px = RectI::from_ltrb(rect.left, rect.top, rect.right, rect.bottom);
    if is_snap_worthy_window_rect(bounds_px) {
        ctx.windows.push(WindowRect { bounds_px });
    }

    1
}

/// Enumerates visible, non-minimized, non-cloaked top-level windows (excluding our own PID and
/// tiny windows <= 20x20 px) in front-to-back Z-order using `DWMWA_EXTENDED_FRAME_BOUNDS`.
pub fn visible_windows_excluding_self() -> Vec<WindowRect> {
    // SAFETY: `GetCurrentProcessId` always returns the calling process's PID.
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut ctx = EnumContext {
        self_pid,
        windows: Vec::new(),
    };
    // SAFETY: `ctx` remains alive and exclusively borrowed for the synchronous `EnumWindows` call.
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_proc),
            (&mut ctx as *mut EnumContext) as LPARAM,
        );
    }
    ctx.windows
}
