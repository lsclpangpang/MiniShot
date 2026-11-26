//! Native Windows dialogs: folder picker and modal error/info message boxes.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::HWND;

/// Opens a native folder browser dialog (`SHBrowseForFolderW` with modern UI style).
pub fn pick_folder(owner: HWND, title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let _ = (owner, title, initial_dir);
    todo!("Stage 2 minishot-win-platform: implement pick_folder")
}

/// Shows an error `MessageBoxW`.
pub fn show_error(owner: HWND, title: &str, message: &str) {
    let _ = (owner, title, message);
    todo!("Stage 2 minishot-win-platform: implement show_error")
}

/// Shows an informational `MessageBoxW`.
pub fn show_info(owner: HWND, title: &str, message: &str) {
    let _ = (owner, title, message);
    todo!("Stage 2 minishot-win-platform: implement show_info")
}
