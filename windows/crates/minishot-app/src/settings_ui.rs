//! Cross-platform DPI-scaled layout, hit-testing, and `tiny-skia` vector chrome rendering
//! for the modern card-based Windows Settings window.

use minishot_core::{PointI, RectI};
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

use crate::common::dip_to_px;

/// Interactive elements inside `SettingsWindow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsHitTarget {
    CaptureHotkey,
    ScrollHotkey,
    DoneAction(usize),
    ImageFormat(usize),
    SaveDirBox,
    BrowseSaveDir,
    ScrollMode(usize),
    AutostartToggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingSlot {
    Capture,
    Scroll,
}

#[derive(Debug, Clone, Copy)]
pub struct SettingsRenderState {
    pub done_index: usize,
    pub format_index: usize,
    pub scroll_index: usize,
    pub launch_at_login: bool,
    pub recording: Option<RecordingSlot>,
    pub hovered: Option<SettingsHitTarget>,
    pub pressed: Option<SettingsHitTarget>,
}

/// Complete DPI-scaled pixel geometry for the card-based Windows Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsLayoutPx {
    pub scale_x100: i32,
    pub client_w: i32,
    pub client_h: i32,
    pub pad_x: i32,
    pub card_pad_x: i32,
    pub row_h: i32,
    pub card_radius: i32,
    pub ctrl_radius: i32,

    // Header banner
    pub header_icon: RectI,
    pub header_title: RectI,
    pub header_subtitle: RectI,
    pub version_badge_right: i32,
    pub version_badge_y: i32,
    pub version_badge_h: i32,
    pub version_badge_pad_x: i32,

    // Section 1: Hotkeys
    pub sec_hotkey_title: RectI,
    pub card_hotkey: RectI,
    pub divider_hotkey: i32,
    pub row_capture_label: RectI,
    pub btn_capture_hk: RectI,
    pub row_scroll_label: RectI,
    pub btn_scroll_hk: RectI,

    // Section 2: Output
    pub sec_output_title: RectI,
    pub card_output: RectI,
    pub divider_output_1: i32,
    pub divider_output_2: i32,
    pub row_done_label: RectI,
    pub seg_done_track: RectI,
    pub seg_done_items: [RectI; 3],
    pub row_format_label: RectI,
    pub seg_format_track: RectI,
    pub seg_format_items: [RectI; 2],
    pub row_save_dir_label: RectI,
    pub save_dir_box: RectI,
    pub btn_browse: RectI,

    // Section 3: Long Screenshot
    pub sec_scroll_title: RectI,
    pub card_scroll: RectI,
    pub row_scroll_mode_label: RectI,
    pub seg_scroll_track: RectI,
    pub seg_scroll_items: [RectI; 2],
    pub scroll_hint_rect: RectI,

    // Section 4: General & About
    pub sec_general_title: RectI,
    pub card_general: RectI,
    pub divider_general: i32,
    pub row_autostart_hit: RectI,
    pub row_autostart_label: RectI,
    pub toggle_autostart: RectI,
    pub row_version_label: RectI,
    pub row_version_value: RectI,
}

impl SettingsLayoutPx {
    /// Computes the header version badge rect right-aligned to the card edge given measured text width.
    pub fn version_badge_rect(&self, text_w_px: i32) -> RectI {
        let min_w = (self.version_badge_pad_x * 2) + 32;
        let max_w = (self.version_badge_right - self.header_title.x - 8).max(min_w);
        let w = (text_w_px + self.version_badge_pad_x * 2).clamp(min_w, max_w);
        RectI::new(
            self.version_badge_right - w,
            self.version_badge_y,
            w,
            self.version_badge_h,
        )
    }

    /// Hit-tests a client-area physical pixel point against all interactive settings controls.
    pub fn hit_test(&self, pt: PointI) -> Option<SettingsHitTarget> {
        if self.btn_capture_hk.contains_point(pt) {
            return Some(SettingsHitTarget::CaptureHotkey);
        }
        if self.btn_scroll_hk.contains_point(pt) {
            return Some(SettingsHitTarget::ScrollHotkey);
        }
        for (i, r) in self.seg_done_items.iter().enumerate() {
            if r.contains_point(pt) {
                return Some(SettingsHitTarget::DoneAction(i));
            }
        }
        for (i, r) in self.seg_format_items.iter().enumerate() {
            if r.contains_point(pt) {
                return Some(SettingsHitTarget::ImageFormat(i));
            }
        }
        if self.btn_browse.contains_point(pt) {
            return Some(SettingsHitTarget::BrowseSaveDir);
        }
        if self.save_dir_box.contains_point(pt) {
            return Some(SettingsHitTarget::SaveDirBox);
        }
        for (i, r) in self.seg_scroll_items.iter().enumerate() {
            if r.contains_point(pt) {
                return Some(SettingsHitTarget::ScrollMode(i));
            }
        }
        if self.row_autostart_hit.contains_point(pt) {
            return Some(SettingsHitTarget::AutostartToggle);
        }
        None
    }
}

fn split_segments<const N: usize>(track: RectI, pad: i32, weights: [f32; N]) -> [RectI; N] {
    let inner_x = track.x + pad;
    let inner_y = track.y + pad;
    let inner_w = (track.width - pad * 2).max(N as i32);
    let inner_h = (track.height - pad * 2).max(4);
    let sum: f32 = weights.iter().sum();

    let mut out = [RectI::default(); N];
    let mut cursor = inner_x;
    for (i, &w) in weights.iter().enumerate() {
        let seg_w = if i + 1 == N {
            (inner_x + inner_w - cursor).max(1)
        } else {
            ((inner_w as f32) * (w / sum)).round() as i32
        };
        out[i] = RectI::new(cursor, inner_y, seg_w, inner_h);
        cursor += seg_w;
    }
    out
}

pub fn compute_settings_layout(scale: f32) -> SettingsLayoutPx {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let px = |dip: f32, min_px: i32| dip_to_px(dip, s, min_px);

    let client_w = px(520.0, 480);
    let pad_x = px(20.0, 16);
    let card_w = client_w - pad_x * 2;
    let card_pad_x = px(16.0, 12);
    let inner_left = pad_x + card_pad_x;
    let inner_right = pad_x + card_w - card_pad_x;
    let inner_w = inner_right - inner_left;

    let row_h = px(42.0, 36);
    let ctrl_h = px(28.0, 24);
    let seg_h = px(30.0, 26);
    let seg_pad = px(3.0, 2);
    let sec_title_h = px(18.0, 16);
    let sec_title_gap = px(6.0, 4);
    let section_gap = px(12.0, 10);
    let card_radius = px(10.0, 8);
    let ctrl_radius = px(6.0, 5);
    let top_margin = px(16.0, 12);
    let bottom_margin = px(16.0, 12);

    // Header banner
    let header_y = top_margin;
    let icon_sz = px(38.0, 32);
    let header_icon = RectI::new(pad_x, header_y + px(2.0, 1), icon_sz, icon_sz);
    let title_x = header_icon.right() + px(12.0, 10);
    let header_title = RectI::new(title_x, header_y, px(160.0, 130), px(22.0, 18));
    let header_subtitle = RectI::new(
        title_x,
        header_title.bottom() + px(2.0, 1),
        px(200.0, 160),
        px(16.0, 14),
    );
    let version_badge_h = px(24.0, 20);
    let version_badge_y = header_icon.y + (icon_sz - version_badge_h) / 2;
    let version_badge_right = pad_x + card_w;
    let version_badge_pad_x = px(10.0, 8);

    let mut y = header_icon.bottom() + px(14.0, 12);

    // Section 1: 快捷键
    let sec_hotkey_title = RectI::new(pad_x + px(4.0, 2), y, card_w, sec_title_h);
    y += sec_title_h + sec_title_gap;
    let card_hotkey = RectI::new(pad_x, y, card_w, row_h * 2);
    let divider_hotkey = y + row_h;

    let hk_w = px(176.0, 150);
    let hk_x = inner_right - hk_w;
    let ctrl_y_off = (row_h - ctrl_h) / 2;
    let seg_y_off = (row_h - seg_h) / 2;

    let row_capture_label = RectI::new(inner_left, y, hk_x - inner_left - px(8.0, 6), row_h);
    let btn_capture_hk = RectI::new(hk_x, y + ctrl_y_off, hk_w, ctrl_h);
    let row_scroll_label = RectI::new(inner_left, y + row_h, hk_x - inner_left - px(8.0, 6), row_h);
    let btn_scroll_hk = RectI::new(hk_x, y + row_h + ctrl_y_off, hk_w, ctrl_h);

    y = card_hotkey.bottom() + section_gap;

    // Section 2: 输出
    let sec_output_title = RectI::new(pad_x + px(4.0, 2), y, card_w, sec_title_h);
    y += sec_title_h + sec_title_gap;
    let card_output = RectI::new(pad_x, y, card_w, row_h * 3);
    let divider_output_1 = y + row_h;
    let divider_output_2 = y + row_h * 2;

    let done_w = px(292.0, 252);
    let done_x = inner_right - done_w;
    let row_done_label = RectI::new(inner_left, y, done_x - inner_left - px(8.0, 6), row_h);
    let seg_done_track = RectI::new(done_x, y + seg_y_off, done_w, seg_h);
    let seg_done_items = split_segments(seg_done_track, seg_pad, [1.14, 0.93, 0.93]);

    let fmt_y = y + row_h;
    let fmt_w = px(160.0, 136);
    let fmt_x = inner_right - fmt_w;
    let row_format_label = RectI::new(inner_left, fmt_y, fmt_x - inner_left - px(8.0, 6), row_h);
    let seg_format_track = RectI::new(fmt_x, fmt_y + seg_y_off, fmt_w, seg_h);
    let seg_format_items = split_segments(seg_format_track, seg_pad, [1.0, 1.0]);

    let dir_y = y + row_h * 2;
    let browse_w = px(68.0, 58);
    let browse_gap = px(8.0, 6);
    let dir_box_w = px(256.0, 210);
    let dir_box_x = inner_right - browse_w - browse_gap - dir_box_w;
    let row_save_dir_label = RectI::new(
        inner_left,
        dir_y,
        dir_box_x - inner_left - px(8.0, 6),
        row_h,
    );
    let save_dir_box = RectI::new(dir_box_x, dir_y + ctrl_y_off, dir_box_w, ctrl_h);
    let btn_browse = RectI::new(inner_right - browse_w, dir_y + ctrl_y_off, browse_w, ctrl_h);

    y = card_output.bottom() + section_gap;

    // Section 3: 长截图
    let sec_scroll_title = RectI::new(pad_x + px(4.0, 2), y, card_w, sec_title_h);
    y += sec_title_h + sec_title_gap;
    let hint_h = px(28.0, 24);
    let card_scroll_h = row_h + hint_h + px(6.0, 4);
    let card_scroll = RectI::new(pad_x, y, card_w, card_scroll_h);

    let scroll_w = px(188.0, 160);
    let scroll_x = inner_right - scroll_w;
    let row_scroll_mode_label =
        RectI::new(inner_left, y, scroll_x - inner_left - px(8.0, 6), row_h);
    let seg_scroll_track = RectI::new(scroll_x, y + seg_y_off, scroll_w, seg_h);
    let seg_scroll_items = split_segments(seg_scroll_track, seg_pad, [1.0, 1.0]);
    let scroll_hint_rect = RectI::new(inner_left, y + row_h - px(2.0, 1), inner_w, hint_h);

    y = card_scroll.bottom() + section_gap;

    // Section 4: 通用与关于
    let sec_general_title = RectI::new(pad_x + px(4.0, 2), y, card_w, sec_title_h);
    y += sec_title_h + sec_title_gap;
    let card_general = RectI::new(pad_x, y, card_w, row_h * 2);
    let divider_general = y + row_h;

    let toggle_w = px(42.0, 36);
    let toggle_h = px(22.0, 18);
    let toggle_x = inner_right - toggle_w;
    let toggle_y = y + (row_h - toggle_h) / 2;
    let row_autostart_hit = RectI::new(pad_x + 1, y + 1, card_w - 2, row_h - 2);
    let row_autostart_label = RectI::new(inner_left, y, toggle_x - inner_left - px(10.0, 8), row_h);
    let toggle_autostart = RectI::new(toggle_x, toggle_y, toggle_w, toggle_h);

    let ver_y = y + row_h;
    let ver_val_w = px(220.0, 180);
    let row_version_label = RectI::new(inner_left, ver_y, inner_w - ver_val_w, row_h);
    let row_version_value = RectI::new(inner_right - ver_val_w, ver_y, ver_val_w, row_h);

    let client_h = card_general.bottom() + bottom_margin;

    SettingsLayoutPx {
        scale_x100: (s * 100.0).round() as i32,
        client_w,
        client_h,
        pad_x,
        card_pad_x,
        row_h,
        card_radius,
        ctrl_radius,
        header_icon,
        header_title,
        header_subtitle,
        version_badge_right,
        version_badge_y,
        version_badge_h,
        version_badge_pad_x,
        sec_hotkey_title,
        card_hotkey,
        divider_hotkey,
        row_capture_label,
        btn_capture_hk,
        row_scroll_label,
        btn_scroll_hk,
        sec_output_title,
        card_output,
        divider_output_1,
        divider_output_2,
        row_done_label,
        seg_done_track,
        seg_done_items,
        row_format_label,
        seg_format_track,
        seg_format_items,
        row_save_dir_label,
        save_dir_box,
        btn_browse,
        sec_scroll_title,
        card_scroll,
        row_scroll_mode_label,
        seg_scroll_track,
        seg_scroll_items,
        scroll_hint_rect,
        sec_general_title,
        card_general,
        divider_general,
        row_autostart_hit,
        row_autostart_label,
        toggle_autostart,
        row_version_label,
        row_version_value,
    }
}

/// Renders all vector surfaces (canvas backdrop, cards, dividers, brand icon, segmented controls,
/// hotkey chips, path box, browse button, toggle switch, and header version pill) into `pixmap`.
pub fn render_settings_chrome(
    pixmap: &mut Pixmap,
    layout: &SettingsLayoutPx,
    state: &SettingsRenderState,
    version_badge_rect: RectI,
) {
    let scale = (layout.scale_x100 as f32 / 100.0).max(1.0);

    // 1. Soft cool-gray Fluent background (#F3F5F8)
    pixmap.fill(Color::from_rgba8(243, 245, 248, 255));

    // 2. Header brand icon & version pill badge
    draw_app_icon_badge(pixmap, layout.header_icon, scale);
    let badge_r = (version_badge_rect.height as f32) * 0.5;
    fill_rounded_rect(
        pixmap,
        version_badge_rect,
        badge_r,
        Color::from_rgba8(239, 246, 255, 255),
    );
    stroke_rounded_rect(
        pixmap,
        version_badge_rect,
        badge_r,
        1.0 * scale.min(1.5),
        Color::from_rgba8(191, 219, 254, 255),
    );

    // 3. Four grouped cards with soft elevation shadow + hairline border
    let card_r = layout.card_radius as f32;
    for card in [
        layout.card_hotkey,
        layout.card_output,
        layout.card_scroll,
        layout.card_general,
    ] {
        draw_card(pixmap, card, card_r, scale);
    }

    // Subtle row highlight when hovering the autostart row
    if state.hovered == Some(SettingsHitTarget::AutostartToggle) {
        let fill = if state.pressed == Some(SettingsHitTarget::AutostartToggle) {
            Color::from_rgba8(241, 245, 249, 255)
        } else {
            Color::from_rgba8(248, 250, 252, 255)
        };
        fill_top_rounded_rect(
            pixmap,
            layout.row_autostart_hit,
            (card_r - 1.0).max(2.0),
            fill,
        );
    }

    // Card inner row dividers
    let div_x1 = (layout.pad_x + layout.card_pad_x) as f32;
    let div_x2 = (layout.client_w - layout.pad_x - layout.card_pad_x) as f32;
    for div_y in [
        layout.divider_hotkey,
        layout.divider_output_1,
        layout.divider_output_2,
        layout.divider_general,
    ] {
        draw_h_divider(pixmap, div_x1, div_x2, div_y as f32, scale);
    }

    let ctrl_r = layout.ctrl_radius as f32;

    // 4. Hotkey recorder chips
    draw_hotkey_chip(
        pixmap,
        layout.btn_capture_hk,
        ctrl_r,
        scale,
        state.recording == Some(RecordingSlot::Capture),
        state.hovered == Some(SettingsHitTarget::CaptureHotkey),
        state.pressed == Some(SettingsHitTarget::CaptureHotkey),
    );
    draw_hotkey_chip(
        pixmap,
        layout.btn_scroll_hk,
        ctrl_r,
        scale,
        state.recording == Some(RecordingSlot::Scroll),
        state.hovered == Some(SettingsHitTarget::ScrollHotkey),
        state.pressed == Some(SettingsHitTarget::ScrollHotkey),
    );

    // 5. Segmented controls
    draw_segmented_control(
        pixmap,
        layout.seg_done_track,
        &layout.seg_done_items,
        state.done_index,
        |i| state.hovered == Some(SettingsHitTarget::DoneAction(i)),
        ctrl_r + 1.0,
        scale,
    );
    draw_segmented_control(
        pixmap,
        layout.seg_format_track,
        &layout.seg_format_items,
        state.format_index,
        |i| state.hovered == Some(SettingsHitTarget::ImageFormat(i)),
        ctrl_r + 1.0,
        scale,
    );
    draw_segmented_control(
        pixmap,
        layout.seg_scroll_track,
        &layout.seg_scroll_items,
        state.scroll_index,
        |i| state.hovered == Some(SettingsHitTarget::ScrollMode(i)),
        ctrl_r + 1.0,
        scale,
    );

    // 6. Save path display box & Browse button
    let dir_hover = state.hovered == Some(SettingsHitTarget::SaveDirBox);
    fill_rounded_rect(
        pixmap,
        layout.save_dir_box,
        ctrl_r,
        if dir_hover {
            Color::from_rgba8(243, 246, 250, 255)
        } else {
            Color::from_rgba8(248, 249, 251, 255)
        },
    );
    stroke_rounded_rect(
        pixmap,
        layout.save_dir_box,
        ctrl_r,
        1.0 * scale.min(1.5),
        if dir_hover {
            Color::from_rgba8(198, 207, 222, 255)
        } else {
            Color::from_rgba8(224, 229, 238, 255)
        },
    );

    draw_secondary_button(
        pixmap,
        layout.btn_browse,
        ctrl_r,
        scale,
        state.hovered == Some(SettingsHitTarget::BrowseSaveDir),
        state.pressed == Some(SettingsHitTarget::BrowseSaveDir),
    );

    // 7. Modern Toggle Switch (Autostart)
    draw_toggle_switch(
        pixmap,
        layout.toggle_autostart,
        state.launch_at_login,
        state.hovered == Some(SettingsHitTarget::AutostartToggle),
        scale,
    );
}

fn draw_card(pixmap: &mut Pixmap, rect: RectI, radius: f32, scale: f32) {
    // Subtle soft bottom shadow
    let shadow = RectI::new(
        rect.x,
        rect.y + dip_to_px(1.5, scale, 1),
        rect.width,
        rect.height,
    );
    fill_rounded_rect(pixmap, shadow, radius, Color::from_rgba8(16, 24, 40, 12));
    // Crisp white card
    fill_rounded_rect(pixmap, rect, radius, Color::from_rgba8(255, 255, 255, 255));
    // Hairline border
    stroke_rounded_rect(
        pixmap,
        rect,
        radius,
        1.0 * scale.min(1.5),
        Color::from_rgba8(226, 230, 238, 255),
    );
}

fn draw_h_divider(pixmap: &mut Pixmap, x1: f32, x2: f32, y: f32, scale: f32) {
    let mut pb = PathBuilder::new();
    let y_mid = y + 0.5;
    pb.move_to(x1, y_mid);
    pb.line_to(x2, y_mid);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(238, 241, 246, 255));
        let stroke = Stroke {
            width: (1.0 * scale.min(1.5)).max(1.0),
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_hotkey_chip(
    pixmap: &mut Pixmap,
    rect: RectI,
    radius: f32,
    scale: f32,
    recording: bool,
    hovered: bool,
    pressed: bool,
) {
    let (fill, border, border_w) = if recording {
        (
            Color::from_rgba8(239, 246, 255, 255),
            Color::from_rgba8(37, 99, 235, 255),
            1.6 * scale.min(1.5),
        )
    } else if pressed {
        (
            Color::from_rgba8(229, 234, 242, 255),
            Color::from_rgba8(186, 196, 212, 255),
            1.0 * scale.min(1.5),
        )
    } else if hovered {
        (
            Color::from_rgba8(241, 244, 249, 255),
            Color::from_rgba8(196, 205, 220, 255),
            1.0 * scale.min(1.5),
        )
    } else {
        (
            Color::from_rgba8(248, 249, 251, 255),
            Color::from_rgba8(216, 222, 232, 255),
            1.0 * scale.min(1.5),
        )
    };
    fill_rounded_rect(pixmap, rect, radius, fill);
    stroke_rounded_rect(pixmap, rect, radius, border_w, border);
}

fn draw_secondary_button(
    pixmap: &mut Pixmap,
    rect: RectI,
    radius: f32,
    scale: f32,
    hovered: bool,
    pressed: bool,
) {
    let (fill, border) = if pressed {
        (
            Color::from_rgba8(231, 236, 244, 255),
            Color::from_rgba8(186, 196, 212, 255),
        )
    } else if hovered {
        (
            Color::from_rgba8(243, 246, 251, 255),
            Color::from_rgba8(195, 205, 220, 255),
        )
    } else {
        (
            Color::from_rgba8(255, 255, 255, 255),
            Color::from_rgba8(214, 220, 231, 255),
        )
    };
    fill_rounded_rect(pixmap, rect, radius, fill);
    stroke_rounded_rect(pixmap, rect, radius, 1.0 * scale.min(1.5), border);
}

fn draw_segmented_control<F: Fn(usize) -> bool>(
    pixmap: &mut Pixmap,
    track: RectI,
    items: &[RectI],
    selected: usize,
    is_hovered: F,
    track_radius: f32,
    scale: f32,
) {
    fill_rounded_rect(
        pixmap,
        track,
        track_radius,
        Color::from_rgba8(236, 239, 244, 255),
    );
    let item_r = (track_radius - 2.0).max(3.0);
    for (i, &item) in items.iter().enumerate() {
        if i == selected {
            let shadow = RectI::new(item.x, item.y + 1, item.width, item.height);
            fill_rounded_rect(pixmap, shadow, item_r, Color::from_rgba8(16, 24, 40, 18));
            fill_rounded_rect(pixmap, item, item_r, Color::from_rgba8(255, 255, 255, 255));
            stroke_rounded_rect(
                pixmap,
                item,
                item_r,
                1.0 * scale.min(1.5),
                Color::from_rgba8(216, 222, 233, 255),
            );
        } else if is_hovered(i) {
            fill_rounded_rect(pixmap, item, item_r, Color::from_rgba8(226, 231, 240, 255));
        }
    }
}

fn draw_toggle_switch(pixmap: &mut Pixmap, rect: RectI, on: bool, hovered: bool, scale: f32) {
    let radius = (rect.height as f32) * 0.5;
    let track_color = match (on, hovered) {
        (true, true) => Color::from_rgba8(29, 78, 216, 255),
        (true, false) => Color::from_rgba8(37, 99, 235, 255),
        (false, true) => Color::from_rgba8(178, 190, 206, 255),
        (false, false) => Color::from_rgba8(203, 213, 225, 255),
    };
    fill_rounded_rect(pixmap, rect, radius, track_color);

    let inset = (3.0 * scale).round().max(2.0);
    let knob_r = ((rect.height as f32) * 0.5 - inset).max(3.0);
    let cy = rect.y as f32 + (rect.height as f32) * 0.5;
    let cx = if on {
        rect.right() as f32 - inset - knob_r
    } else {
        rect.x as f32 + inset + knob_r
    };
    // Soft thumb shadow + white thumb
    fill_circle(
        pixmap,
        cx,
        cy + (1.0 * scale).max(1.0),
        knob_r,
        Color::from_rgba8(16, 24, 40, 32),
    );
    fill_circle(
        pixmap,
        cx,
        cy,
        knob_r,
        Color::from_rgba8(255, 255, 255, 255),
    );
}

/// Draws the MiniShot blue rounded camera-viewfinder icon badge cleanly at any DPI.
fn draw_app_icon_badge(pixmap: &mut Pixmap, rect: RectI, scale: f32) {
    let r = (rect.width as f32) * 0.24;
    let shadow = RectI::new(
        rect.x,
        rect.y + dip_to_px(1.5, scale, 1),
        rect.width,
        rect.height,
    );
    fill_rounded_rect(pixmap, shadow, r, Color::from_rgba8(37, 99, 235, 42));
    fill_rounded_rect(pixmap, rect, r, Color::from_rgba8(37, 99, 235, 255));

    // White viewfinder corners + center aperture dot
    let pad = (rect.width as f32) * 0.24;
    let arm = (rect.width as f32) * 0.19;
    let x0 = rect.x as f32 + pad;
    let y0 = rect.y as f32 + pad;
    let x1 = rect.right() as f32 - pad;
    let y1 = rect.bottom() as f32 - pad;

    let mut pb = PathBuilder::new();
    // Top-left corner
    pb.move_to(x0, y0 + arm);
    pb.line_to(x0, y0);
    pb.line_to(x0 + arm, y0);
    // Top-right corner
    pb.move_to(x1 - arm, y0);
    pb.line_to(x1, y0);
    pb.line_to(x1, y0 + arm);
    // Bottom-right corner
    pb.move_to(x1, y1 - arm);
    pb.line_to(x1, y1);
    pb.line_to(x1 - arm, y1);
    // Bottom-left corner
    pb.move_to(x0 + arm, y1);
    pb.line_to(x0, y1);
    pb.line_to(x0, y1 - arm);

    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(Color::from_rgba8(255, 255, 255, 255));
        let stroke = Stroke {
            width: (2.2 * scale).max(1.8),
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    let cx = rect.x as f32 + (rect.width as f32) * 0.5;
    let cy = rect.y as f32 + (rect.height as f32) * 0.5;
    fill_circle(
        pixmap,
        cx,
        cy,
        (rect.width as f32) * 0.11,
        Color::from_rgba8(255, 255, 255, 255),
    );
}

fn rounded_rect_path(rect: RectI, radius: f32) -> Option<Path> {
    if rect.width <= 0 || rect.height <= 0 {
        return None;
    }
    let x = rect.x as f32;
    let y = rect.y as f32;
    let w = rect.width as f32;
    let h = rect.height as f32;
    let r = radius.clamp(0.0, (w * 0.5).min(h * 0.5));
    let k = r * 0.552_284_8;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_top_rounded_rect(pixmap: &mut Pixmap, rect: RectI, radius: f32, color: Color) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let x = rect.x as f32;
    let y = rect.y as f32;
    let w = rect.width as f32;
    let h = rect.height as f32;
    let r = radius.clamp(0.0, (w * 0.5).min(h));
    let k = r * 0.552_284_8;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(color);
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn fill_rounded_rect(pixmap: &mut Pixmap, rect: RectI, radius: f32, color: Color) {
    if let Some(path) = rounded_rect_path(rect, radius) {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(color);
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke_rounded_rect(pixmap: &mut Pixmap, rect: RectI, radius: f32, width: f32, color: Color) {
    // Inset stroke by half width so the border sits strictly inside `rect`.
    let inset_r = RectI::new(rect.x, rect.y, rect.width, rect.height);
    if inset_r.width <= 1 || inset_r.height <= 1 {
        return;
    }
    let half = width * 0.5;
    let x = inset_r.x as f32 + half;
    let y = inset_r.y as f32 + half;
    let w = (inset_r.width as f32 - width).max(0.5);
    let h = (inset_r.height as f32 - width).max(0.5);
    let r = (radius - half).clamp(0.0, (w * 0.5).min(h * 0.5));
    let k = r * 0.552_284_8;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();

    if let Some(path) = pb.finish() {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(color);
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn fill_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, radius: f32, color: Color) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(color);
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_card_layout_fits_all_controls_and_hit_tests_across_dpi_scales() {
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let l = compute_settings_layout(scale);
            let bounds = RectI::new(0, 0, l.client_w, l.client_h);

            // Cards must never overlap and must fit strictly inside client bounds with bottom margin.
            assert!(l.header_icon.bottom() < l.sec_hotkey_title.y);
            assert!(l.card_hotkey.bottom() < l.sec_output_title.y);
            assert!(l.card_output.bottom() < l.sec_scroll_title.y);
            assert!(l.card_scroll.bottom() < l.sec_general_title.y);
            assert!(l.card_general.bottom() + dip_to_px(12.0, scale, 12) <= l.client_h);

            // Verify every interactive hit target resolves cleanly at its own center.
            let center = |r: RectI| PointI::new(r.x + r.width / 2, r.y + r.height / 2);
            assert_eq!(
                l.hit_test(center(l.btn_capture_hk)),
                Some(SettingsHitTarget::CaptureHotkey)
            );
            assert_eq!(
                l.hit_test(center(l.btn_scroll_hk)),
                Some(SettingsHitTarget::ScrollHotkey)
            );
            for i in 0..3 {
                assert_eq!(
                    l.hit_test(center(l.seg_done_items[i])),
                    Some(SettingsHitTarget::DoneAction(i))
                );
            }
            for i in 0..2 {
                assert_eq!(
                    l.hit_test(center(l.seg_format_items[i])),
                    Some(SettingsHitTarget::ImageFormat(i))
                );
                assert_eq!(
                    l.hit_test(center(l.seg_scroll_items[i])),
                    Some(SettingsHitTarget::ScrollMode(i))
                );
            }
            assert_eq!(
                l.hit_test(center(l.save_dir_box)),
                Some(SettingsHitTarget::SaveDirBox)
            );
            assert_eq!(
                l.hit_test(center(l.btn_browse)),
                Some(SettingsHitTarget::BrowseSaveDir)
            );
            assert_eq!(
                l.hit_test(center(l.toggle_autostart)),
                Some(SettingsHitTarget::AutostartToggle)
            );
            // Non-interactive margin returns None.
            assert_eq!(l.hit_test(PointI::new(2, 2)), None);

            // Labels have positive width and do not overlap right-side controls.
            assert!(l.row_done_label.width > dip_to_px(80.0, scale, 60));
            assert!(l.row_save_dir_label.width > dip_to_px(60.0, scale, 50));
            assert!(bounds.contains_point(PointI::new(
                l.card_general.right() - 1,
                l.card_general.bottom() - 1
            )));
        }
    }

    #[test]
    fn settings_chrome_renders_cleanly_at_hidpi() {
        let layout = compute_settings_layout(1.5);
        let mut pixmap = Pixmap::new(layout.client_w as u32, layout.client_h as u32).unwrap();
        let state = SettingsRenderState {
            done_index: 0,
            format_index: 0,
            scroll_index: 0,
            launch_at_login: true,
            recording: Some(RecordingSlot::Capture),
            hovered: Some(SettingsHitTarget::BrowseSaveDir),
            pressed: None,
        };
        let badge = layout.version_badge_rect(140);
        render_settings_chrome(&mut pixmap, &layout, &state, badge);

        // Background pixel at top-left corner is #F3F5F8.
        let bg = pixmap.pixel(2, 2).unwrap();
        assert_eq!(
            (bg.red(), bg.green(), bg.blue(), bg.alpha()),
            (243, 245, 248, 255)
        );

        // Card interior pixel is pure white.
        let card_px = pixmap
            .pixel(
                (layout.card_hotkey.x + 20) as u32,
                (layout.card_hotkey.y + 10) as u32,
            )
            .unwrap();
        assert_eq!(
            (card_px.red(), card_px.green(), card_px.blue()),
            (255, 255, 255)
        );

        // Toggle switch ON center-left is accent blue (#2563EB).
        let toggle_px = pixmap
            .pixel(
                (layout.toggle_autostart.x + 10) as u32,
                (layout.toggle_autostart.y + layout.toggle_autostart.height / 2) as u32,
            )
            .unwrap();
        assert_eq!(
            (toggle_px.red(), toggle_px.green(), toggle_px.blue()),
            (37, 99, 235)
        );
    }
}
