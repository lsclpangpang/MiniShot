//! Per-Monitor-V2 DPI awareness and multi-monitor physical geometry enumeration.

use std::mem::size_of;
use std::ptr;

use minishot_canvas::MonitorInfo;
use minishot_core::{PointI, RectI, BASE_DPI};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, S_OK};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwareness,
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
    PROCESS_PER_MONITOR_DPI_AWARE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, SetProcessDPIAware, MONITORINFOF_PRIMARY,
};

use crate::raii::last_win32_error;
use crate::PlatformError;

/// Enables `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` programmatically (in addition to `app.manifest`).
pub fn enable_per_monitor_dpi_awareness() {
    // SAFETY: Process-wide DPI awareness setup; falls back cleanly on older Windows versions
    // or when already declared in the application manifest.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 {
            return;
        }
        if SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE) == S_OK {
            return;
        }
        let _ = SetProcessDPIAware();
    }
}

struct EnumMonitorEntry {
    is_primary: bool,
    bounds_px: RectI,
    work_area_px: RectI,
    scale: f32,
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _clip_rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if lparam == 0 || hmonitor.is_null() {
        return 1;
    }

    let entries = &mut *(lparam as *mut Vec<EnumMonitorEntry>);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rcWork: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        dwFlags: 0,
    };

    if GetMonitorInfoW(hmonitor, &mut info) == 0 {
        return 1;
    }

    let bounds_px = RectI::from_ltrb(
        info.rcMonitor.left,
        info.rcMonitor.top,
        info.rcMonitor.right,
        info.rcMonitor.bottom,
    );
    if bounds_px.is_empty() {
        return 1;
    }

    let work_area_px = RectI::from_ltrb(
        info.rcWork.left,
        info.rcWork.top,
        info.rcWork.right,
        info.rcWork.bottom,
    );
    let scale = monitor_scale_for_hmonitor(hmonitor);
    let is_primary = (info.dwFlags & MONITORINFOF_PRIMARY) != 0;

    entries.push(EnumMonitorEntry {
        is_primary,
        bounds_px,
        work_area_px,
        scale,
    });
    1
}

fn monitor_scale_for_hmonitor(hmonitor: HMONITOR) -> f32 {
    if hmonitor.is_null() {
        return 1.0;
    }
    let mut dpi_x: u32 = 0;
    let mut dpi_y: u32 = 0;
    // SAFETY: `hmonitor` is non-null and out pointers are valid stack locals.
    let hr = unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if hr == S_OK && dpi_x > 0 {
        dpi_x as f32 / BASE_DPI
    } else {
        1.0
    }
}

/// Enumerates all active monitors with physical pixel bounds, work areas, and scale (`dpi / 96.0`).
///
/// The primary display is placed first (`id = 0`), followed by remaining displays ordered
/// left-to-right, top-to-bottom.
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    let mut entries: Vec<EnumMonitorEntry> = Vec::new();
    // SAFETY: `entries` remains alive and exclusively borrowed for the synchronous enumeration.
    let ok = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(monitor_enum_proc),
            (&mut entries as *mut Vec<EnumMonitorEntry>) as LPARAM,
        )
    };
    if ok == 0 {
        return Err(last_win32_error("EnumDisplayMonitors"));
    }
    if entries.is_empty() {
        return Err(PlatformError::Capture(
            "no active display monitors found".to_string(),
        ));
    }

    entries.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.bounds_px.x.cmp(&b.bounds_px.x))
            .then_with(|| a.bounds_px.y.cmp(&b.bounds_px.y))
    });

    Ok(entries
        .into_iter()
        .enumerate()
        .map(|(id, entry)| MonitorInfo {
            id,
            bounds_px: entry.bounds_px,
            work_area_px: entry.work_area_px,
            scale: entry.scale,
        })
        .collect())
}

/// Returns the display scale factor (`dpi / 96.0`) for `hwnd`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn monitor_scale_for_hwnd(hwnd: HWND) -> f32 {
    if !hwnd.is_null() {
        // SAFETY: `GetDpiForWindow` returns 0 if `hwnd` is invalid.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            return dpi as f32 / BASE_DPI;
        }
        // SAFETY: Fallback to the nearest monitor's effective DPI.
        let hmonitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if !hmonitor.is_null() {
            return monitor_scale_for_hmonitor(hmonitor);
        }
    }

    // SAFETY: `GetDpiForSystem` returns the system DPI (or 0 on failure).
    let sys_dpi = unsafe { GetDpiForSystem() };
    if sys_dpi > 0 {
        sys_dpi as f32 / BASE_DPI
    } else {
        1.0
    }
}

/// Returns the current cursor position in virtual-desktop physical pixels.
pub fn cursor_position_px() -> Option<PointI> {
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: `pt` is a valid stack `POINT`.
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some(PointI::new(pt.x, pt.y))
    } else {
        None
    }
}
