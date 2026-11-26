//! Launch-at-login persistence via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::ptr;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, MAX_PATH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Registry::{
    RegDeleteValueW, RegQueryValueExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE,
    REG_SZ,
};

use crate::raii::{last_win32_error, RegKeyGuard};
use crate::util::{encode_utf16le_null_bytes, format_quoted_exe_path};
use crate::{to_wide_null, PlatformError};

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE_NAME: &str = "MiniShot";

fn current_executable_path() -> Result<String, PlatformError> {
    let mut cap = MAX_PATH as usize;
    loop {
        let mut buf = vec![0u16; cap];
        // SAFETY: Passing NULL retrieves the path of the current process executable into `buf`.
        let len = unsafe { GetModuleFileNameW(ptr::null_mut(), buf.as_mut_ptr(), cap as u32) };
        if len == 0 {
            return Err(last_win32_error("GetModuleFileNameW"));
        }
        let len_usize = len as usize;
        if len_usize < cap {
            return Ok(String::from_utf16_lossy(&buf[..len_usize]));
        }
        if cap < 32_768 {
            cap *= 2;
            continue;
        }
        // SAFETY: Reads thread-local error code from `GetModuleFileNameW`.
        let err = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            api: "GetModuleFileNameW",
            code: err,
        });
    }
}

/// Returns `true` if MiniShot is registered in `HKCU\...\Run`.
pub fn is_launch_at_login_enabled() -> bool {
    let subkey_w = to_wide_null(RUN_SUBKEY);
    let Ok(key) = RegKeyGuard::open(HKEY_CURRENT_USER, &subkey_w, KEY_READ) else {
        return false;
    };

    let name_w = to_wide_null(RUN_VALUE_NAME);
    let mut value_type: u32 = 0;
    let mut byte_len: u32 = 0;
    // SAFETY: Querying size & type only (`lpData = NULL`) for a NUL-terminated value name.
    let status = unsafe {
        RegQueryValueExW(
            key.raw(),
            name_w.as_ptr(),
            ptr::null(),
            &mut value_type,
            ptr::null_mut(),
            &mut byte_len,
        )
    };
    status == ERROR_SUCCESS && value_type == REG_SZ && byte_len > 2
}

/// Registers or removes the current executable path under `HKCU\...\Run\MiniShot`.
pub fn set_launch_at_login(enabled: bool) -> Result<(), PlatformError> {
    let subkey_w = to_wide_null(RUN_SUBKEY);
    let name_w = to_wide_null(RUN_VALUE_NAME);

    if enabled {
        let exe_path = current_executable_path()?;
        let quoted = format_quoted_exe_path(&exe_path);
        let value_bytes = encode_utf16le_null_bytes(&quoted)?;
        let value_len = u32::try_from(value_bytes.len()).map_err(|_| PlatformError::Win32 {
            api: "RegSetValueExW",
            code: ERROR_INSUFFICIENT_BUFFER,
        })?;

        let key = RegKeyGuard::create_or_open(HKEY_CURRENT_USER, &subkey_w, KEY_SET_VALUE)
            .map_err(|code| PlatformError::Win32 {
                api: "RegCreateKeyW",
                code,
            })?;

        // SAFETY: `key` is open with `KEY_SET_VALUE`, `name_w` is NUL-terminated, and
        // `value_bytes` holds a NUL-terminated UTF-16LE REG_SZ string of length `value_len`.
        let status = unsafe {
            RegSetValueExW(
                key.raw(),
                name_w.as_ptr(),
                0,
                REG_SZ,
                value_bytes.as_ptr(),
                value_len,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Win32 {
                api: "RegSetValueExW",
                code: status,
            });
        }
        Ok(())
    } else {
        let key = match RegKeyGuard::open(HKEY_CURRENT_USER, &subkey_w, KEY_SET_VALUE) {
            Ok(key) => key,
            Err(ERROR_FILE_NOT_FOUND) => return Ok(()),
            Err(code) => {
                return Err(PlatformError::Win32 {
                    api: "RegOpenKeyExW",
                    code,
                });
            }
        };

        // SAFETY: `key` is open with `KEY_SET_VALUE` and `name_w` is NUL-terminated.
        let status = unsafe { RegDeleteValueW(key.raw(), name_w.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(PlatformError::Win32 {
                api: "RegDeleteValueW",
                code: status,
            })
        }
    }
}
