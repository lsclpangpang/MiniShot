//! Synthetic mouse positioning and vertical wheel events for auto-scrolling capture.

use std::mem::size_of;
use std::sync::atomic::AtomicBool;

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;

use crate::util::{run_chunked_scroll_with, sleep_cancellable};

/// Moves the system cursor to virtual-desktop physical pixel `(x, y)`.
pub fn move_cursor_px(x: i32, y: i32) {
    // SAFETY: `SetCursorPos` safely clamps out-of-range coordinates to the virtual screen.
    unsafe {
        let _ = SetCursorPos(x, y);
    }
}

/// Sends a single vertical mouse wheel event (`delta` in Win32 wheel units; negative scrolls down,
/// `120` = one `WHEEL_DELTA` detent).
pub fn send_vertical_wheel(delta: i32) {
    if delta == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: `input` is a valid initialized `INPUT` struct of size `size_of::<INPUT>()`.
    unsafe {
        let _ = SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

/// Sends a chunked vertical wheel scroll (matching macOS `ScrollSession.scroll(by:at:)`),
/// aborting immediately if `stop_flag` is set before or between chunks.
/// Returns `true` if completed, or `false` if cancelled via `stop_flag`.
pub fn send_chunked_scroll(
    cursor_x: i32,
    cursor_y: i32,
    total_delta: i32,
    chunks: u32,
    chunk_delay_ms: u64,
    post_delay_ms: u64,
    stop_flag: &AtomicBool,
) -> bool {
    run_chunked_scroll_with(
        cursor_x,
        cursor_y,
        total_delta,
        chunks,
        chunk_delay_ms,
        post_delay_ms,
        stop_flag,
        move_cursor_px,
        send_vertical_wheel,
        sleep_cancellable,
    )
}
