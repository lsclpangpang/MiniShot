//! Native Win32 settings dialog: hotkey recorders, after-capture behavior, save directory picker,
//! PNG/JPG format, manual/auto scroll mode, and launch-at-login toggle.

use minishot_core::Settings;
use windows_sys::Win32::Foundation::HWND;

#[allow(dead_code)]
pub struct SettingsWindowHost {
    hwnd: HWND,
}

#[allow(dead_code)]
impl SettingsWindowHost {
    pub fn open_or_focus(
        owner_hwnd: HWND,
        current: &Settings,
        on_change: Box<dyn Fn(Settings)>,
        on_suspend_hotkeys: Box<dyn Fn(bool)>,
    ) -> Option<Self> {
        let _ = (owner_hwnd, current, on_change, on_suspend_hotkeys);
        todo!("Stage 2 minishot-app: implement SettingsWindowHost::open_or_focus")
    }

    pub const fn hwnd(&self) -> HWND {
        self.hwnd
    }
}
