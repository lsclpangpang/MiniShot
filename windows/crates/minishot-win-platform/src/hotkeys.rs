//! Global system hotkey registration via Win32 `RegisterHotKey` / `UnregisterHotKey`.

use minishot_core::{KeyCombo, Modifiers};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    VK_RETURN,
};

use crate::util::modifiers_to_win32_flags;
use crate::PlatformError;

pub const HOTKEY_ID_CAPTURE: i32 = 1;
pub const HOTKEY_ID_SCROLL: i32 = 2;
pub const HOTKEY_ID_SCROLL_DONE: i32 = 90;

/// Converts `Modifiers` to Win32 `MOD_* | MOD_NOREPEAT` flags.
pub fn modifiers_to_win32(modifiers: Modifiers) -> u32 {
    debug_assert_eq!(MOD_ALT, crate::util::WIN32_MOD_ALT);
    debug_assert_eq!(MOD_CONTROL, crate::util::WIN32_MOD_CONTROL);
    debug_assert_eq!(MOD_SHIFT, crate::util::WIN32_MOD_SHIFT);
    debug_assert_eq!(MOD_WIN, crate::util::WIN32_MOD_WIN);
    debug_assert_eq!(MOD_NOREPEAT, crate::util::WIN32_MOD_NOREPEAT);
    modifiers_to_win32_flags(modifiers)
}

/// Registers a global hotkey on `hwnd`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn register_hotkey(hwnd: HWND, id: i32, combo: &KeyCombo) -> Result<(), PlatformError> {
    if combo.vk == 0 {
        return Err(PlatformError::HotKeyConflict {
            display: combo.display.clone(),
        });
    }

    // Clear any prior binding on the same ID before registering the new combination.
    unregister_hotkey(hwnd, id);

    let fs_modifiers = modifiers_to_win32(combo.modifiers);
    // SAFETY: `RegisterHotKey` accepts a valid window handle (or NULL for thread-message delivery).
    if unsafe { RegisterHotKey(hwnd, id, fs_modifiers, combo.vk) } == 0 {
        return Err(PlatformError::HotKeyConflict {
            display: combo.display.clone(),
        });
    }
    Ok(())
}

/// Unregisters a previously registered hotkey `id` on `hwnd` (no-op if not registered).
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn unregister_hotkey(hwnd: HWND, id: i32) {
    // SAFETY: Safe to call even when `id` is not currently registered; Windows simply returns FALSE.
    unsafe {
        let _ = UnregisterHotKey(hwnd, id);
    }
}

/// RAII manager for global hotkeys bound to a single owner `HWND`.
///
/// Automatically unregisters all tracked hotkeys on `Drop`.
pub struct HotKeyManager {
    hwnd: HWND,
    registered_ids: Vec<i32>,
}

impl HotKeyManager {
    pub const fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered_ids: Vec::new(),
        }
    }

    pub fn register(&mut self, id: i32, combo: &KeyCombo) -> Result<(), PlatformError> {
        register_hotkey(self.hwnd, id, combo)?;
        if !self.registered_ids.contains(&id) {
            self.registered_ids.push(id);
        }
        Ok(())
    }

    /// Registers a bare global `Enter` hotkey (typically `HOTKEY_ID_SCROLL_DONE` during scroll capture).
    pub fn register_enter(&mut self, id: i32) -> Result<(), PlatformError> {
        let enter = KeyCombo {
            vk: VK_RETURN as u32,
            modifiers: Modifiers::NONE,
            display: "Enter".to_string(),
        };
        self.register(id, &enter)
    }

    pub fn unregister(&mut self, id: i32) {
        unregister_hotkey(self.hwnd, id);
        self.registered_ids.retain(|&existing| existing != id);
    }

    pub fn unregister_all(&mut self) {
        for id in self.registered_ids.drain(..) {
            unregister_hotkey(self.hwnd, id);
        }
    }
}

impl Drop for HotKeyManager {
    fn drop(&mut self) {
        self.unregister_all();
    }
}
