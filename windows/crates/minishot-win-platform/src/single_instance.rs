//! Named Win32 mutex ensuring only one MiniShot tray instance runs per user session.

use std::ffi::c_void;
use std::ptr;

use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE,
};

use crate::{to_wide_null, PlatformError};

// Declared directly so `single_instance` does not require enabling `Win32_Security` in `windows-sys`
// when passing a null `LPSECURITY_ATTRIBUTES` pointer.
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const c_void,
        b_initial_owner: BOOL,
        lp_name: PCWSTR,
    ) -> HANDLE;
}

pub const DEFAULT_MUTEX_NAME: &str = "Local\\MiniShotSingleInstanceMutex";

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquires the named mutex. Returns `Ok(None)` if another instance already holds it.
    pub fn acquire(name: &str) -> Result<Option<Self>, PlatformError> {
        let name_w = to_wide_null(name);
        // SAFETY: `name_w` is a NUL-terminated UTF-16 string; NULL security attributes use default ACL.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name_w.as_ptr()) };
        // SAFETY: Must read `GetLastError()` immediately after `CreateMutexW`.
        let err = unsafe { GetLastError() };
        if handle.is_null() {
            return Err(PlatformError::Win32 {
                api: "CreateMutexW",
                code: err,
            });
        }
        if err == ERROR_ALREADY_EXISTS {
            // SAFETY: Close our handle to the existing mutex before reporting duplicate instance.
            unsafe {
                CloseHandle(handle);
            }
            return Ok(None);
        }
        Ok(Some(Self { handle }))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` is owned exclusively by this guard.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}
