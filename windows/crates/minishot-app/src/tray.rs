//! System tray icon (`Shell_NotifyIconW`) and context menu matching macOS `AppDelegate`.

use std::mem::size_of;
use std::ptr;

use minishot_core::Settings;
use minishot_win_platform::to_wide_null;
use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics,
    LoadIconW, LoadImageW, PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, SM_CXSMICON,
    SM_CYSMICON, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

use crate::common::{format_tray_capture_label, format_tray_scroll_label};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;

const TRAY_ICON_ID: u32 = 1;
const IDM_CAPTURE: usize = 1001;
const IDM_SCROLL_CAPTURE: usize = 1002;
const IDM_SETTINGS: usize = 1003;
const IDM_QUIT: usize = 1004;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Capture,
    ScrollCapture,
    Settings,
    Quit,
}

pub struct TrayIcon {
    hwnd: HWND,
    id: u32,
    icon: HICON,
    owns_icon: bool,
    installed: bool,
}

impl TrayIcon {
    /// Installs the MiniShot notification-area icon owned by `hwnd`.
    pub fn install(hwnd: HWND) -> Option<Self> {
        let (icon, owns_icon) = load_app_icon();
        let mut tray = Self {
            hwnd,
            id: TRAY_ICON_ID,
            icon,
            owns_icon,
            installed: false,
        };
        if tray.add_icon() {
            Some(tray)
        } else {
            None
        }
    }

    /// Re-registers the tray icon after Explorer restarts (`TaskbarCreated`).
    pub fn reinstall(&mut self) {
        self.installed = false;
        let _ = self.add_icon();
    }

    fn add_icon(&mut self) -> bool {
        let mut nid = self.base_nid();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = self.icon;
        write_wide_tip(&mut nid.szTip, "MiniShot");

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
        self.installed = ok;
        ok
    }

    fn base_nid(&self) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = self.id;
        nid
    }

    /// Displays the context menu at the cursor position and returns the chosen action, if any.
    pub fn show_context_menu(&self, settings: &Settings) -> Option<TrayAction> {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }

            let capture_label = to_wide_null(&format_tray_capture_label(
                &settings.capture_hotkey.display,
            ));
            let scroll_label =
                to_wide_null(&format_tray_scroll_label(&settings.scroll_hotkey.display));
            let settings_label = to_wide_null("设置…");
            let quit_label = to_wide_null("退出 MiniShot");

            AppendMenuW(menu, MF_STRING, IDM_CAPTURE, capture_label.as_ptr());
            AppendMenuW(menu, MF_STRING, IDM_SCROLL_CAPTURE, scroll_label.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(menu, MF_STRING, IDM_SETTINGS, settings_label.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(menu, MF_STRING, IDM_QUIT, quit_label.as_ptr());

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);

            // Standard Win32 tray idiom: bring owner foreground before TrackPopupMenuEx and
            // post WM_NULL afterward so clicking outside reliably dismisses the popup menu.
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_LEFTALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                self.hwnd,
                ptr::null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);

            match cmd as usize {
                IDM_CAPTURE => Some(TrayAction::Capture),
                IDM_SCROLL_CAPTURE => Some(TrayAction::ScrollCapture),
                IDM_SETTINGS => Some(TrayAction::Settings),
                IDM_QUIT => Some(TrayAction::Quit),
                _ => None,
            }
        }
    }

    pub fn remove(&mut self) {
        if !self.installed {
            return;
        }
        let nid = self.base_nid();
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.installed = false;
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
        if self.owns_icon && !self.icon.is_null() {
            unsafe {
                DestroyIcon(self.icon);
            }
            self.icon = ptr::null_mut();
        }
    }
}

/// Loads the embedded application icon (resource ID 1) sized for the tray, falling back to `IDI_APPLICATION`.
pub fn load_app_icon() -> (HICON, bool) {
    unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let sized = LoadImageW(
            hinstance,
            1usize as PCWSTR,
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        );
        if !sized.is_null() {
            return (sized as HICON, true);
        }

        let loaded = LoadIconW(hinstance, 1usize as PCWSTR);
        if !loaded.is_null() {
            return (loaded, false);
        }

        (LoadIconW(ptr::null_mut(), IDI_APPLICATION), false)
    }
}

/// Loads a standard-size application icon (resource ID 1) for top-level windows.
pub fn load_window_icon() -> HICON {
    unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let loaded = LoadIconW(hinstance, 1usize as PCWSTR);
        if !loaded.is_null() {
            loaded
        } else {
            LoadIconW(ptr::null_mut(), IDI_APPLICATION)
        }
    }
}

fn write_wide_tip(dst: &mut [u16], text: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let max_chars = dst.len() - 1;
    for (slot, unit) in dst.iter_mut().take(max_chars).zip(text.encode_utf16()) {
        *slot = unit;
    }
}
