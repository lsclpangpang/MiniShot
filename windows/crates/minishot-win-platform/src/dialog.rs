//! Native Windows dialogs: folder picker and modal error/info message boxes.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, MAX_PATH};
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListEx, BFFM_INITIALIZED, BFFM_SETSELECTIONW,
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, SendMessageW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND,
};

use crate::raii::{CoTaskMemGuard, ComGuard};
use crate::to_wide_null;

unsafe extern "system" fn browse_callback_proc(
    hwnd: HWND,
    msg: u32,
    _lparam: LPARAM,
    lpdata: LPARAM,
) -> i32 {
    if msg == BFFM_INITIALIZED && lpdata != 0 {
        let _ = SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, lpdata);
    }
    0
}

/// Opens a native folder browser dialog (`SHBrowseForFolderW` with modern UI style).
pub fn pick_folder(owner: HWND, title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let _com = ComGuard::init_sta();

    let title_w = to_wide_null(title);
    let initial_w: Option<Vec<u16>> = initial_dir.map(|dir| {
        dir.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    });

    let mut display_name = [0u16; MAX_PATH as usize];
    let bi = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: ptr::null_mut(),
        pszDisplayName: display_name.as_mut_ptr(),
        lpszTitle: title_w.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: initial_w.as_ref().map(|_| browse_callback_proc as _),
        lParam: initial_w
            .as_ref()
            .map_or(0, |w| w.as_ptr() as LPARAM),
        iImage: 0,
    };

    // SAFETY: All pointers in `bi` remain live for the synchronous modal `SHBrowseForFolderW` call.
    let pidl = CoTaskMemGuard::new(unsafe { SHBrowseForFolderW(&bi) })?;

    let mut path_buf = vec![0u16; 4096];
    // SAFETY: `pidl` is a valid PIDL owned by `CoTaskMemGuard` and `path_buf` has 4096 u16 slots.
    let ok = unsafe {
        SHGetPathFromIDListEx(
            pidl.as_ptr(),
            path_buf.as_mut_ptr(),
            path_buf.len() as u32,
            0,
        )
    };
    if ok == 0 {
        return None;
    }

    let end = path_buf
        .iter()
        .position(|&u| u == 0)
        .unwrap_or(path_buf.len());
    if end == 0 {
        return None;
    }

    Some(PathBuf::from(OsString::from_wide(&path_buf[..end])))
}

/// Shows an error `MessageBoxW`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn show_error(owner: HWND, title: &str, message: &str) {
    let title_w = to_wide_null(title);
    let msg_w = to_wide_null(message);
    // SAFETY: Both strings are NUL-terminated UTF-16.
    unsafe {
        let _ = MessageBoxW(
            owner,
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Shows an informational `MessageBoxW`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn show_info(owner: HWND, title: &str, message: &str) {
    let title_w = to_wide_null(title);
    let msg_w = to_wide_null(message);
    // SAFETY: Both strings are NUL-terminated UTF-16.
    unsafe {
        let _ = MessageBoxW(
            owner,
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
}
