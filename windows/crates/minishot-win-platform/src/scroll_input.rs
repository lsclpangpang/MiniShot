//! Synthetic mouse positioning and vertical wheel events for auto-scrolling capture.

/// Moves the system cursor to virtual-desktop physical pixel `(x, y)`.
pub fn move_cursor_px(x: i32, y: i32) {
    let _ = (x, y);
    todo!("Stage 2 minishot-win-platform: implement move_cursor_px")
}

/// Sends a single vertical mouse wheel event (`delta` in Win32 wheel units; negative scrolls down,
/// `120` = one `WHEEL_DELTA` detent).
pub fn send_vertical_wheel(delta: i32) {
    let _ = delta;
    todo!("Stage 2 minishot-win-platform: implement send_vertical_wheel")
}

/// Sends a chunked vertical wheel scroll (matching macOS `ScrollSession.scroll(by:at:)`).
pub fn send_chunked_scroll(
    cursor_x: i32,
    cursor_y: i32,
    total_delta: i32,
    chunks: u32,
    chunk_delay_ms: u64,
    post_delay_ms: u64,
) {
    let _ = (
        cursor_x,
        cursor_y,
        total_delta,
        chunks,
        chunk_delay_ms,
        post_delay_ms,
    );
    todo!("Stage 2 minishot-win-platform: implement send_chunked_scroll")
}
