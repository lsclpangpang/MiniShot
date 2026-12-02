#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg_attr(not(windows), allow(dead_code))]
mod common;
#[cfg_attr(not(windows), allow(dead_code))]
mod settings_ui;

#[cfg(windows)]
mod controller;
#[cfg(windows)]
mod dib;
#[cfg(windows)]
mod editor_window;
#[cfg(windows)]
mod inline_edit;
#[cfg(windows)]
mod overlay_window;
#[cfg(windows)]
mod scroll_session;
#[cfg(windows)]
mod settings_window;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
fn main() {
    controller::run_app();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("MiniShot Windows binary targets Windows (x86_64-pc-windows-msvc).");
}
