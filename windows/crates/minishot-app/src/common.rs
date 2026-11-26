//! Cross-platform pure helpers for `minishot-app`:
//! pixel channel swizzling/premultiplication, virtual-key translation, geometry layout math,
//! auto-scroll control decisions, and Win32 multiline text newline normalization.

use minishot_canvas::OverlayKey;
use minishot_core::stitch::{
    StitchStepResult, AUTO_MAX_FAILURES, AUTO_MAX_STALLS, AUTO_STEP_FRACTION,
};
use minishot_core::{RectI, SizeF};

/// Standard Win32 `WHEEL_DELTA` (120 units per mouse wheel detent).
pub const WIN32_WHEEL_DELTA: f32 = 120.0;

// Win32 Virtual-Key constants duplicated as plain `u32` so pure logic compiles and tests on all hosts.
pub const VK_BACK_CODE: u32 = 0x08;
pub const VK_RETURN_CODE: u32 = 0x0D;
pub const VK_SHIFT_CODE: u32 = 0x10;
pub const VK_CONTROL_CODE: u32 = 0x11;
pub const VK_MENU_CODE: u32 = 0x12;
pub const VK_ESCAPE_CODE: u32 = 0x1B;
pub const VK_LEFT_CODE: u32 = 0x25;
pub const VK_UP_CODE: u32 = 0x26;
pub const VK_RIGHT_CODE: u32 = 0x27;
pub const VK_DOWN_CODE: u32 = 0x28;
pub const VK_DELETE_CODE: u32 = 0x2E;
pub const VK_LWIN_CODE: u32 = 0x5B;
pub const VK_RWIN_CODE: u32 = 0x5C;
pub const VK_LSHIFT_CODE: u32 = 0xA0;
pub const VK_RSHIFT_CODE: u32 = 0xA1;
pub const VK_LCONTROL_CODE: u32 = 0xA2;
pub const VK_RCONTROL_CODE: u32 = 0xA3;
pub const VK_LMENU_CODE: u32 = 0xA4;
pub const VK_RMENU_CODE: u32 = 0xA5;

/// Converts unpremultiplied RGBA8 pixels into BGRA8 (for opaque Win32 GDI `BitBlt`).
pub fn rgba_to_bgra_into(src_rgba: &[u8], dst_bgra: &mut [u8]) {
    let pixel_count = (src_rgba.len() / 4).min(dst_bgra.len() / 4);
    for i in 0..pixel_count {
        let off = i * 4;
        dst_bgra[off] = src_rgba[off + 2];
        dst_bgra[off + 1] = src_rgba[off + 1];
        dst_bgra[off + 2] = src_rgba[off];
        dst_bgra[off + 3] = src_rgba[off + 3];
    }
}

/// Converts already-premultiplied RGBA8 pixels (such as `tiny_skia::Pixmap::data()`)
/// into premultiplied BGRA8 (suitable for both `BitBlt` and `UpdateLayeredWindow` `AC_SRC_ALPHA`).
pub fn premultiplied_rgba_to_bgra_into(src_premul_rgba: &[u8], dst_premul_bgra: &mut [u8]) {
    rgba_to_bgra_into(src_premul_rgba, dst_premul_bgra);
}

/// Converts unpremultiplied RGBA8 pixels into premultiplied BGRA8 for `UpdateLayeredWindow`.
pub fn rgba_to_premultiplied_bgra_into(src_rgba: &[u8], dst_premul_bgra: &mut [u8]) {
    let pixel_count = (src_rgba.len() / 4).min(dst_premul_bgra.len() / 4);
    for i in 0..pixel_count {
        let off = i * 4;
        let r = src_rgba[off] as u16;
        let g = src_rgba[off + 1] as u16;
        let b = src_rgba[off + 2] as u16;
        let a = src_rgba[off + 3] as u16;
        dst_premul_bgra[off] = ((b * a + 127) / 255) as u8;
        dst_premul_bgra[off + 1] = ((g * a + 127) / 255) as u8;
        dst_premul_bgra[off + 2] = ((r * a + 127) / 255) as u8;
        dst_premul_bgra[off + 3] = a as u8;
    }
}

/// Normalizes Unix LF (`\n`) into Win32 multiline `EDIT` CRLF (`\r\n`).
pub fn lf_to_crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push_str("\r\n");
        } else if ch == '\n' {
            out.push_str("\r\n");
        } else {
            out.push(ch);
        }
    }
    out
}

/// Normalizes Win32 multiline `EDIT` CRLF (`\r\n`) or stray CR (`\r`) back to `\n`.
pub fn crlf_to_lf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Returns `true` if `vk` is a standalone modifier key that should not finish hotkey recording.
pub const fn is_modifier_vk(vk: u32) -> bool {
    matches!(
        vk,
        VK_SHIFT_CODE
            | VK_CONTROL_CODE
            | VK_MENU_CODE
            | VK_LWIN_CODE
            | VK_RWIN_CODE
            | VK_LSHIFT_CODE
            | VK_RSHIFT_CODE
            | VK_LCONTROL_CODE
            | VK_RCONTROL_CODE
            | VK_LMENU_CODE
            | VK_RMENU_CODE
    )
}

/// Maps a Win32 Virtual-Key code into an `OverlayKey` understood by `OverlayState::key_down`.
pub fn vk_to_overlay_key(vk: u32) -> Option<OverlayKey> {
    match vk {
        VK_ESCAPE_CODE => Some(OverlayKey::Escape),
        VK_RETURN_CODE => Some(OverlayKey::Enter),
        VK_BACK_CODE | VK_DELETE_CODE => Some(OverlayKey::Delete),
        VK_LEFT_CODE => Some(OverlayKey::Left),
        VK_RIGHT_CODE => Some(OverlayKey::Right),
        VK_UP_CODE => Some(OverlayKey::Up),
        VK_DOWN_CODE => Some(OverlayKey::Down),
        0x41..=0x5A => {
            let lower = (vk as u8 - b'A' + b'a') as char;
            Some(OverlayKey::Char(lower))
        }
        0x30..=0x39 => Some(OverlayKey::Char(vk as u8 as char)),
        _ => None,
    }
}

/// Formats tray menu labels with the active shortcut display string.
pub fn format_tray_capture_label(hotkey_display: &str) -> String {
    format!("截图（{hotkey_display}）")
}

pub fn format_tray_scroll_label(hotkey_display: &str) -> String {
    format!("长截图（{hotkey_display}）")
}

/// Scales logical DIPs to physical pixels, clamping to at least `min_px`.
pub fn dip_to_px(dip: f32, scale: f32, min_px: i32) -> i32 {
    let s = if scale > 0.0 { scale } else { 1.0 };
    ((dip * s).round() as i32).max(min_px)
}

/// Computes the outer bounds of `BorderWindow` so the dashed border sits completely OUTSIDE `selection_px`.
pub fn compute_border_window_rect(selection_px: RectI, scale: f32) -> (RectI, i32) {
    let pad = dip_to_px(4.0, scale, 4);
    let rect = RectI::new(
        selection_px.x - pad,
        selection_px.y - pad,
        selection_px.width + pad * 2,
        selection_px.height + pad * 2,
    );
    (rect, pad)
}

/// Places the floating `ScrollPanel` beside `selection_px` within `work_area_px`
/// (prefer right side, fallback left side, fallback inside right edge), matching macOS `ScrollPanel`.
pub fn compute_scroll_panel_rect(
    selection_px: RectI,
    work_area_px: RectI,
    panel_w_px: i32,
    panel_h_px: i32,
    scale: f32,
) -> RectI {
    let gap = dip_to_px(12.0, scale, 8);
    let mut x = selection_px.right() + gap;
    if x + panel_w_px > work_area_px.right() {
        x = selection_px.x - gap - panel_w_px;
        if x < work_area_px.x {
            x = (work_area_px.right() - panel_w_px - gap).max(work_area_px.x);
        }
    }
    let max_y = (work_area_px.bottom() - panel_h_px).max(work_area_px.y);
    let y = selection_px.y.clamp(work_area_px.y, max_y);
    RectI::new(x, y, panel_w_px, panel_h_px)
}

/// Computes the total signed Win32 mouse-wheel delta for one auto-scroll step (~60% viewport height).
///
/// Typical Windows browsers scroll ~100 DIPs per wheel detent (120 units), while native list/text
/// views scroll ~60 DIPs per detent. Scaling `step_dip * (120 / 100)` yields ~60% viewport motion
/// in browsers and ~36% in native apps, preserving reliable overlap for stitching in both.
pub fn compute_auto_wheel_delta(selection_height_px: i32, scale: f32, wheel_sign: i32) -> i32 {
    let s = if scale > 0.0 { scale } else { 1.0 };
    let height_dip = (selection_height_px.max(1) as f32) / s;
    let step_dip = height_dip * AUTO_STEP_FRACTION;
    let raw_units = (step_dip * (WIN32_WHEEL_DELTA / 100.0)).round();
    let max_units = (height_dip * 0.75 * (WIN32_WHEEL_DELTA / 100.0))
        .round()
        .max(WIN32_WHEEL_DELTA);
    let clamped = raw_units.clamp(WIN32_WHEEL_DELTA, max_units) as i32;
    let sign = if wheel_sign >= 0 { 1 } else { -1 };
    clamped * sign
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoScrollDecision {
    Continue,
    StopAndFinish,
}

/// Pure state tracker for auto-scroll direction flipping, stall detection, and failure limits.
#[derive(Debug, Clone)]
pub struct AutoScrollTracker {
    pub wheel_sign: i32,
    pub stalls: u32,
    pub failures: u32,
    pub flipped: bool,
}

impl Default for AutoScrollTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoScrollTracker {
    pub const fn new() -> Self {
        Self {
            wheel_sign: -1,
            stalls: 0,
            failures: 0,
            flipped: false,
        }
    }

    pub fn on_step(&mut self, step: StitchStepResult, appended_count: usize) -> AutoScrollDecision {
        match step {
            StitchStepResult::Appended { .. } => {
                self.stalls = 0;
                self.failures = 0;
                AutoScrollDecision::Continue
            }
            StitchStepResult::Unchanged => {
                if appended_count == 0 && !self.flipped {
                    self.flipped = true;
                    self.wheel_sign = -self.wheel_sign;
                    AutoScrollDecision::Continue
                } else {
                    self.stalls += 1;
                    if self.stalls >= AUTO_MAX_STALLS {
                        AutoScrollDecision::StopAndFinish
                    } else {
                        AutoScrollDecision::Continue
                    }
                }
            }
            StitchStepResult::Backward => {
                if !self.flipped {
                    self.flipped = true;
                    self.wheel_sign = -self.wheel_sign;
                    AutoScrollDecision::Continue
                } else {
                    self.stalls += 1;
                    if self.stalls >= AUTO_MAX_STALLS {
                        AutoScrollDecision::StopAndFinish
                    } else {
                        AutoScrollDecision::Continue
                    }
                }
            }
            StitchStepResult::Failed => {
                self.failures += 1;
                if self.failures >= AUTO_MAX_FAILURES {
                    AutoScrollDecision::StopAndFinish
                } else {
                    AutoScrollDecision::Continue
                }
            }
            StitchStepResult::LimitReached { .. } => AutoScrollDecision::StopAndFinish,
        }
    }
}

/// Computes initial editor client size in logical DIPs, fitting the stitched image and toolbar
/// within 90% of the monitor work area (parity with macOS `EditorWindow.swift`).
pub fn compute_editor_initial_client_dip(
    image_dip: SizeF,
    toolbar_dip: SizeF,
    work_area_dip: SizeF,
) -> SizeF {
    let max_w = (work_area_dip.width * 0.9).max(480.0);
    let max_h = (work_area_dip.height * 0.9).max(300.0);
    let width = (image_dip.width + 40.0)
        .max(toolbar_dip.width + 40.0)
        .max(480.0)
        .min(max_w);
    let height = (image_dip.height + toolbar_dip.height + 60.0)
        .max(300.0)
        .min(max_h);
    SizeF::new(width.round(), height.round())
}

/// Clamps a scroll offset to `[0, max(0, content - viewport)]`.
pub fn clamp_scroll_offset(pos: i32, content_size: i32, viewport_size: i32) -> i32 {
    let max_pos = (content_size - viewport_size).max(0);
    pos.clamp(0, max_pos)
}

/// Computes the editor canvas viewport height below the pinned top toolbar and re-clamps `scroll_y`.
pub fn compute_editor_viewport_and_scroll(
    client_h_px: i32,
    toolbar_bar_h_px: i32,
    content_h_px: i32,
    scroll_y_px: i32,
) -> (i32, i32) {
    let viewport_h = (client_h_px - toolbar_bar_h_px).max(1);
    let clamped_y = clamp_scroll_offset(scroll_y_px, content_h_px, viewport_h);
    (viewport_h, clamped_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_bgra_swizzles_channels() {
        let src = [10u8, 20, 30, 255, 200, 150, 100, 128];
        let mut dst = [0u8; 8];
        rgba_to_bgra_into(&src, &mut dst);
        assert_eq!(dst, [30, 20, 10, 255, 100, 150, 200, 128]);

        let mut premul_dst = [0u8; 8];
        premultiplied_rgba_to_bgra_into(&src, &mut premul_dst);
        assert_eq!(premul_dst, dst);
    }

    #[test]
    fn tray_labels_embed_hotkey_display() {
        assert_eq!(
            format_tray_capture_label("Ctrl+Shift+A"),
            "截图（Ctrl+Shift+A）"
        );
        assert_eq!(
            format_tray_scroll_label("Ctrl+Shift+L"),
            "长截图（Ctrl+Shift+L）"
        );
    }

    #[test]
    fn rgba_to_premultiplied_bgra_scales_by_alpha() {
        let src = [255u8, 100, 50, 0, 255, 128, 0, 128, 10, 20, 30, 255];
        let mut dst = [0u8; 12];
        rgba_to_premultiplied_bgra_into(&src, &mut dst);
        assert_eq!(&dst[0..4], &[0, 0, 0, 0]);
        assert_eq!(&dst[4..8], &[0, 64, 128, 128]);
        assert_eq!(&dst[8..12], &[30, 20, 10, 255]);
    }

    #[test]
    fn crlf_roundtrip_normalization() {
        assert_eq!(lf_to_crlf("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
        assert_eq!(crlf_to_lf("a\r\nb\rc\nd"), "a\nb\nc\nd");
        assert_eq!(
            crlf_to_lf(&lf_to_crlf("第一行\n第二行\n")),
            "第一行\n第二行\n"
        );
    }

    #[test]
    fn vk_to_overlay_key_maps_navigation_and_alphanumerics() {
        assert_eq!(vk_to_overlay_key(VK_ESCAPE_CODE), Some(OverlayKey::Escape));
        assert_eq!(vk_to_overlay_key(VK_RETURN_CODE), Some(OverlayKey::Enter));
        assert_eq!(vk_to_overlay_key(VK_BACK_CODE), Some(OverlayKey::Delete));
        assert_eq!(vk_to_overlay_key(VK_DELETE_CODE), Some(OverlayKey::Delete));
        assert_eq!(vk_to_overlay_key(VK_LEFT_CODE), Some(OverlayKey::Left));
        assert_eq!(vk_to_overlay_key(0x43), Some(OverlayKey::Char('c')));
        assert_eq!(vk_to_overlay_key(0x5A), Some(OverlayKey::Char('z')));
        assert_eq!(vk_to_overlay_key(VK_SHIFT_CODE), None);
        assert!(is_modifier_vk(VK_LCONTROL_CODE));
        assert!(!is_modifier_vk(0x41));
    }

    #[test]
    fn border_window_rect_sits_strictly_outside_selection() {
        let sel = RectI::new(100, 200, 400, 500);
        let (outer, pad) = compute_border_window_rect(sel, 1.5);
        assert_eq!(pad, 6);
        assert_eq!(outer, RectI::new(94, 194, 412, 512));
        assert!(outer.x < sel.x && outer.y < sel.y);
        assert!(outer.right() > sel.right() && outer.bottom() > sel.bottom());
    }

    #[test]
    fn scroll_panel_placement_prefers_right_then_left_then_clamps() {
        let work = RectI::new(0, 0, 1920, 1040);
        // Plenty of room on right
        let p1 = compute_scroll_panel_rect(RectI::new(200, 100, 500, 600), work, 240, 400, 1.0);
        assert_eq!(p1.x, 712);
        assert_eq!(p1.y, 100);

        // Near right edge -> flips to left of selection
        let p2 = compute_scroll_panel_rect(RectI::new(1300, 100, 550, 600), work, 240, 400, 1.0);
        assert_eq!(p2.x, 1300 - 12 - 240);

        // Fullscreen selection -> clamps inside right edge of work area
        let p3 = compute_scroll_panel_rect(RectI::new(0, 0, 1920, 1040), work, 240, 400, 1.0);
        assert_eq!(p3.x, 1920 - 240 - 12);
        assert_eq!(p3.y, 0);
    }

    #[test]
    fn auto_wheel_delta_stays_safe_and_signed() {
        let delta_600 = compute_auto_wheel_delta(600, 1.0, -1);
        assert_eq!(delta_600, -432);
        let delta_hidpi = compute_auto_wheel_delta(1200, 2.0, -1);
        assert_eq!(delta_hidpi, -432);
        let delta_tiny = compute_auto_wheel_delta(80, 1.0, 1);
        assert_eq!(delta_tiny, 120);
    }

    #[test]
    fn auto_scroll_tracker_flips_direction_and_stops_on_limits() {
        let mut t = AutoScrollTracker::new();
        assert_eq!(t.wheel_sign, -1);

        // First unchanged before anything appended flips wheel direction
        assert_eq!(
            t.on_step(StitchStepResult::Unchanged, 0),
            AutoScrollDecision::Continue
        );
        assert_eq!(t.wheel_sign, 1);
        assert!(t.flipped);

        // Appending resets stall/failure counters
        assert_eq!(
            t.on_step(
                StitchStepResult::Appended {
                    dy: 120,
                    total_height: 720
                },
                1
            ),
            AutoScrollDecision::Continue
        );
        assert_eq!(t.stalls, 0);

        // Two consecutive unchanged steps stop auto-scroll
        assert_eq!(
            t.on_step(StitchStepResult::Unchanged, 1),
            AutoScrollDecision::Continue
        );
        assert_eq!(
            t.on_step(StitchStepResult::Unchanged, 1),
            AutoScrollDecision::StopAndFinish
        );

        // Three consecutive failures stop auto-scroll
        let mut t2 = AutoScrollTracker::new();
        assert_eq!(
            t2.on_step(StitchStepResult::Failed, 1),
            AutoScrollDecision::Continue
        );
        assert_eq!(
            t2.on_step(StitchStepResult::Failed, 1),
            AutoScrollDecision::Continue
        );
        assert_eq!(
            t2.on_step(StitchStepResult::Failed, 1),
            AutoScrollDecision::StopAndFinish
        );
    }

    #[test]
    fn editor_sizing_and_scroll_clamp() {
        let sz = compute_editor_initial_client_dip(
            SizeF::new(400.0, 3000.0),
            SizeF::new(520.0, 44.0),
            SizeF::new(1920.0, 1040.0),
        );
        assert_eq!(sz.width, 560.0);
        assert_eq!(sz.height, 936.0);

        assert_eq!(clamp_scroll_offset(-50, 2000, 800), 0);
        assert_eq!(clamp_scroll_offset(500, 2000, 800), 500);
        assert_eq!(clamp_scroll_offset(5000, 2000, 800), 1200);
        assert_eq!(clamp_scroll_offset(100, 500, 800), 0);

        // Expanding toolbar Row 2 shrinks viewport_h (increasing max scroll), and collapsing it
        // grows viewport_h (pulling scroll_y back within the smaller max scroll range).
        let (vh_row1, y1) = compute_editor_viewport_and_scroll(800, 54, 1500, 1000);
        assert_eq!(vh_row1, 746);
        assert_eq!(y1, 754);
        let (vh_row2, y2) = compute_editor_viewport_and_scroll(800, 84, 1500, 1000);
        assert_eq!(vh_row2, 716);
        assert_eq!(y2, 784);
        let (vh_collapsed, y3) = compute_editor_viewport_and_scroll(800, 54, 1500, y2);
        assert_eq!(vh_collapsed, 746);
        assert_eq!(y3, 754);
    }
}
