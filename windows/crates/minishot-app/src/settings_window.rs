//! Modern DPI-scaled card-based Windows settings window:
//! anti-aliased `tiny-skia` Fluent cards, segmented controls, toggle switch, hotkey recorder chips,
//! ClearType `Microsoft YaHei UI` typography, and live version badge.

use std::cell::RefCell;
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;
use std::sync::Once;

use minishot_core::{
    DoneAction, ImageFormat, KeyCombo, Modifiers, PointI, RectI, ScrollMode, Settings,
};
use minishot_win_platform::autostart::{is_launch_at_login_enabled, set_launch_at_login};
use minishot_win_platform::dialog::{pick_folder, show_error};
use minishot_win_platform::dpi::{cursor_position_px, enumerate_monitors};
use minishot_win_platform::to_wide_null;
use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, DeleteObject, DrawTextW, EndPaint, InvalidateRect, SelectObject,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_CALCRECT, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_PATH_ELLIPSIS, DT_RIGHT,
    DT_SINGLELINE, DT_TOP, DT_VCENTER, DT_WORDBREAK, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT,
    HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE,
    VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, IsWindow, LoadCursorW,
    RegisterClassExW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, GWLP_USERDATA,
    HCURSOR, HTCLIENT, IDC_ARROW, IDC_HAND, MB_OK, SW_RESTORE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SYSCHAR, WM_SYSKEYDOWN, WNDCLASSEXW,
    WS_CAPTION, WS_OVERLAPPED, WS_SYSMENU,
};

#[link(name = "user32")]
extern "system" {
    fn MessageBeep(u_type: u32) -> i32;
}

use crate::common::{app_version_display, dip_to_px, is_modifier_vk};
use crate::dib::DibSurface;
use crate::settings_ui::{
    compute_settings_layout, render_settings_chrome, RecordingSlot, SettingsHitTarget,
    SettingsLayoutPx, SettingsRenderState,
};
use crate::tray::load_window_icon;

const SETTINGS_CLASS_NAME: &str = "MiniShotSettingsWindow";
static REGISTER_SETTINGS_CLASS: Once = Once::new();

struct SettingsFonts {
    title: HFONT,
    section: HFONT,
    label: HFONT,
    control: HFONT,
    control_bold: HFONT,
    caption: HFONT,
    badge: HFONT,
}

impl SettingsFonts {
    fn create(scale: f32) -> Self {
        Self {
            title: create_ui_font(16.5, scale, FW_SEMIBOLD as i32),
            section: create_ui_font(11.5, scale, FW_SEMIBOLD as i32),
            label: create_ui_font(13.0, scale, FW_NORMAL as i32),
            control: create_ui_font(12.0, scale, FW_NORMAL as i32),
            control_bold: create_ui_font(12.0, scale, FW_SEMIBOLD as i32),
            caption: create_ui_font(11.0, scale, FW_NORMAL as i32),
            badge: create_ui_font(11.0, scale, FW_SEMIBOLD as i32),
        }
    }

    fn destroy(&mut self) {
        let handles = [
            &mut self.title,
            &mut self.section,
            &mut self.label,
            &mut self.control,
            &mut self.control_bold,
            &mut self.caption,
            &mut self.badge,
        ];
        for h in handles {
            if !h.is_null() {
                unsafe {
                    DeleteObject(*h as HGDIOBJ);
                }
                *h = ptr::null_mut();
            }
        }
    }
}

struct SettingsInner {
    hwnd: HWND,
    scale: f32,
    layout: SettingsLayoutPx,
    version_text: String,
    settings: Settings,
    recording: Option<RecordingSlot>,
    suppress_next_syschar: bool,
    hovered: Option<SettingsHitTarget>,
    pressed: Option<SettingsHitTarget>,
    tracking_mouse: bool,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    fonts: SettingsFonts,
    pixmap: Pixmap,
    surface: DibSurface,
    dirty: bool,
    on_change: Box<dyn Fn(Settings)>,
    on_suspend_hotkeys: Box<dyn Fn(bool)>,
    on_close: Option<Box<dyn FnOnce()>>,
}

impl SettingsInner {
    fn render_state(&self) -> SettingsRenderState {
        let done_index = DoneAction::ALL
            .iter()
            .position(|a| *a == self.settings.after_capture)
            .unwrap_or(0);
        let format_index = ImageFormat::ALL
            .iter()
            .position(|f| *f == self.settings.image_format)
            .unwrap_or(0);
        let scroll_index = ScrollMode::ALL
            .iter()
            .position(|m| *m == self.settings.scroll_mode)
            .unwrap_or(0);
        SettingsRenderState {
            done_index,
            format_index,
            scroll_index,
            launch_at_login: self.settings.launch_at_login,
            recording: self.recording,
            hovered: self.hovered,
            pressed: self.pressed,
        }
    }

    fn redraw_surface(&mut self) {
        let dc = self.surface.mem_dc();
        let badge_text_w = measure_single_line_width(dc, self.fonts.badge, &self.version_text);
        let badge_rect = self.layout.version_badge_rect(badge_text_w);
        let state = self.render_state();

        render_settings_chrome(&mut self.pixmap, &self.layout, &state, badge_rect);
        self.surface.copy_from_pixmap(&self.pixmap);

        let l = self.layout;
        let pad_text_x = dip_to_px(10.0, self.scale, 8);

        let text_primary = rgb_colorref(24, 28, 36);
        let text_secondary = rgb_colorref(92, 101, 119);
        let text_muted = rgb_colorref(115, 125, 143);
        let text_accent = rgb_colorref(29, 78, 216);
        let text_path = rgb_colorref(55, 65, 81);

        // Header text & version pill
        draw_text_rect(
            dc,
            self.fonts.title,
            "MiniShot",
            l.header_title,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.caption,
            "轻量截图与长截图工具",
            l.header_subtitle,
            text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.badge,
            &self.version_text,
            badge_rect,
            text_accent,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        // Section 1: 快捷键
        draw_text_rect(
            dc,
            self.fonts.section,
            "快捷键",
            l.sec_hotkey_title,
            text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.label,
            "截图",
            l.row_capture_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let (cap_text, cap_color, cap_font) = if self.recording == Some(RecordingSlot::Capture) {
            ("请按下快捷键…", text_accent, self.fonts.control_bold)
        } else {
            (
                self.settings.capture_hotkey.display.as_str(),
                text_primary,
                self.fonts.control_bold,
            )
        };
        draw_text_rect(
            dc,
            cap_font,
            cap_text,
            l.btn_capture_hk,
            cap_color,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        draw_text_rect(
            dc,
            self.fonts.label,
            "长截图",
            l.row_scroll_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let (scroll_text, scroll_color, scroll_font) =
            if self.recording == Some(RecordingSlot::Scroll) {
                ("请按下快捷键…", text_accent, self.fonts.control_bold)
            } else {
                (
                    self.settings.scroll_hotkey.display.as_str(),
                    text_primary,
                    self.fonts.control_bold,
                )
            };
        draw_text_rect(
            dc,
            scroll_font,
            scroll_text,
            l.btn_scroll_hk,
            scroll_color,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        // Section 2: 输出
        draw_text_rect(
            dc,
            self.fonts.section,
            "输出",
            l.sec_output_title,
            text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.label,
            "截图完成后",
            l.row_done_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        for (i, action) in DoneAction::ALL.iter().enumerate() {
            let active = i == state.done_index;
            draw_text_rect(
                dc,
                if active {
                    self.fonts.control_bold
                } else {
                    self.fonts.control
                },
                action.title(),
                l.seg_done_items[i],
                if active { text_primary } else { text_secondary },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        draw_text_rect(
            dc,
            self.fonts.label,
            "图片格式",
            l.row_format_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        for (i, fmt) in ImageFormat::ALL.iter().enumerate() {
            let active = i == state.format_index;
            draw_text_rect(
                dc,
                if active {
                    self.fonts.control_bold
                } else {
                    self.fonts.control
                },
                fmt.title(),
                l.seg_format_items[i],
                if active { text_primary } else { text_secondary },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        draw_text_rect(
            dc,
            self.fonts.label,
            "保存位置",
            l.row_save_dir_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let dir_text = self.settings.save_directory.to_string_lossy();
        let dir_text_rect = RectI::new(
            l.save_dir_box.x + pad_text_x,
            l.save_dir_box.y,
            (l.save_dir_box.width - pad_text_x * 2).max(16),
            l.save_dir_box.height,
        );
        draw_text_rect(
            dc,
            self.fonts.control,
            &dir_text,
            dir_text_rect,
            text_path,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_PATH_ELLIPSIS,
        );
        draw_text_rect(
            dc,
            self.fonts.control,
            "选择…",
            l.btn_browse,
            text_primary,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        // Section 3: 长截图
        draw_text_rect(
            dc,
            self.fonts.section,
            "长截图",
            l.sec_scroll_title,
            text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.label,
            "滚动方式",
            l.row_scroll_mode_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        for (i, mode) in ScrollMode::ALL.iter().enumerate() {
            let active = i == state.scroll_index;
            draw_text_rect(
                dc,
                if active {
                    self.fonts.control_bold
                } else {
                    self.fonts.control
                },
                mode.title(),
                l.seg_scroll_items[i],
                if active { text_primary } else { text_secondary },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        draw_text_rect(
            dc,
            self.fonts.caption,
            scroll_mode_hint(self.settings.scroll_mode),
            l.scroll_hint_rect,
            text_muted,
            DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX,
        );

        // Section 4: 通用与关于
        draw_text_rect(
            dc,
            self.fonts.section,
            "通用与关于",
            l.sec_general_title,
            text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.label,
            "开机自动启动 MiniShot",
            l.row_autostart_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.label,
            "当前版本",
            l.row_version_label,
            text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        draw_text_rect(
            dc,
            self.fonts.control,
            &self.version_text,
            l.row_version_value,
            text_secondary,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        self.dirty = false;
    }

    fn mark_dirty(&mut self) -> HWND {
        self.dirty = true;
        self.hwnd
    }
}

pub struct SettingsWindowHost {
    hwnd: HWND,
    inner: Rc<RefCell<SettingsInner>>,
}

impl SettingsWindowHost {
    pub fn open_or_focus(
        _owner_hwnd: HWND,
        current: &Settings,
        on_change: Box<dyn Fn(Settings)>,
        on_suspend_hotkeys: Box<dyn Fn(bool)>,
        on_close: Box<dyn FnOnce()>,
    ) -> Option<Self> {
        if !register_settings_class() {
            return None;
        }

        let (work_px, scale) = pick_monitor_for_settings();
        let layout = compute_settings_layout(scale);
        let client_w = layout.client_w;
        let client_h = layout.client_h;

        let pixmap = Pixmap::new(client_w as u32, client_h as u32)?;
        let surface = DibSurface::new(client_w as u32, client_h as u32)?;

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let dpi = (scale * 96.0).round().max(96.0) as u32;
        let mut adj = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        unsafe {
            AdjustWindowRectExForDpi(&mut adj, style, 0, 0, dpi);
        }
        let outer_w = adj.right - adj.left;
        let outer_h = adj.bottom - adj.top;
        let pos_x = work_px.x + ((work_px.width - outer_w) / 2).max(0);
        let pos_y = work_px.y + ((work_px.height - outer_h) / 2).max(0);

        let cls = to_wide_null(SETTINGS_CLASS_NAME);
        let title = to_wide_null("MiniShot 设置");
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                cls.as_ptr(),
                title.as_ptr(),
                style,
                pos_x,
                pos_y,
                outer_w,
                outer_h,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }

        // Blend Windows 11 titlebar with our #F3F5F8 backdrop (harmless no-op on Windows 10).
        let caption_color = rgb_colorref(243, 245, 248);
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR as u32,
                &caption_color as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
        }

        let mut settings = current.clone();
        settings.launch_at_login = is_launch_at_login_enabled();

        let (cursor_arrow, cursor_hand) = unsafe {
            (
                LoadCursorW(ptr::null_mut(), IDC_ARROW),
                LoadCursorW(ptr::null_mut(), IDC_HAND),
            )
        };

        let inner = Rc::new(RefCell::new(SettingsInner {
            hwnd,
            scale,
            layout,
            version_text: app_version_display(),
            settings,
            recording: None,
            suppress_next_syschar: false,
            hovered: None,
            pressed: None,
            tracking_mouse: false,
            cursor_arrow,
            cursor_hand,
            fonts: SettingsFonts::create(scale),
            pixmap,
            surface,
            dirty: true,
            on_change,
            on_suspend_hotkeys,
            on_close: Some(on_close),
        }));

        let ctx_ptr = Box::into_raw(Box::new(Rc::clone(&inner)));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            InvalidateRect(hwnd, ptr::null(), 0);
        }

        Some(Self { hwnd, inner })
    }

    pub const fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        !self.hwnd.is_null() && unsafe { IsWindow(self.hwnd) != 0 }
    }

    pub fn is_recording(&self) -> bool {
        self.inner
            .try_borrow()
            .is_ok_and(|st| st.recording.is_some())
    }

    pub fn focus(&self) {
        if self.is_open() {
            unsafe {
                ShowWindow(self.hwnd, SW_RESTORE);
                SetForegroundWindow(self.hwnd);
            }
        }
    }

    pub fn close(&mut self) {
        if self.is_open() {
            let h = self.hwnd;
            self.hwnd = ptr::null_mut();
            unsafe {
                DestroyWindow(h);
            }
        }
    }
}

fn scroll_mode_hint(mode: ScrollMode) -> &'static str {
    match mode {
        ScrollMode::Manual => "框选区域后自行滚动页面，MiniShot 在后台实时拼接。",
        ScrollMode::Auto => "MiniShot 自动发送滚轮向下滚动并拼接，到达底部后自动停止。",
    }
}

fn pick_monitor_for_settings() -> (RectI, f32) {
    if let Ok(monitors) = enumerate_monitors() {
        if !monitors.is_empty() {
            let cursor = cursor_position_px();
            let chosen = cursor
                .and_then(|pt| monitors.iter().find(|m| m.bounds_px.contains_point(pt)))
                .unwrap_or(&monitors[0]);
            let s = if chosen.scale > 0.0 {
                chosen.scale
            } else {
                1.0
            };
            return (chosen.work_area_px, s);
        }
    }
    (RectI::new(0, 0, 1920, 1040), 1.0)
}

fn invalidate_hwnd(hwnd: HWND) {
    if !hwnd.is_null() {
        unsafe {
            InvalidateRect(hwnd, ptr::null(), 0);
        }
    }
}

fn stop_recording(inner_rc: &Rc<RefCell<SettingsInner>>) {
    let changed_hwnd = {
        let mut st = inner_rc.borrow_mut();
        st.suppress_next_syschar = false;
        if st.recording.take().is_some() {
            Some(st.mark_dirty())
        } else {
            None
        }
    };
    if let Some(h) = changed_hwnd {
        invalidate_hwnd(h);
        let st = inner_rc.borrow();
        (st.on_suspend_hotkeys)(false);
    }
}

fn start_recording(inner_rc: &Rc<RefCell<SettingsInner>>, slot: RecordingSlot) {
    let action = {
        let mut st = inner_rc.borrow_mut();
        if st.recording == Some(slot) {
            None
        } else {
            let should_suspend = st.recording.is_none();
            st.recording = Some(slot);
            Some((should_suspend, st.mark_dirty()))
        }
    };

    let Some((should_suspend, hwnd)) = action else {
        stop_recording(inner_rc);
        return;
    };

    invalidate_hwnd(hwnd);
    if should_suspend {
        let st = inner_rc.borrow();
        (st.on_suspend_hotkeys)(true);
    }
    unsafe {
        SetFocus(hwnd);
    }
}

fn handle_recorded_key(inner_rc: &Rc<RefCell<SettingsInner>>, vk: u32) -> bool {
    let slot = match inner_rc.borrow().recording {
        Some(s) => s,
        None => return false,
    };

    if vk == VK_ESCAPE as u32 {
        stop_recording(inner_rc);
        return true;
    }
    if is_modifier_vk(vk) {
        return true;
    }

    let modifiers = current_modifiers();
    let Some(combo) = KeyCombo::from_vk_and_modifiers(vk, modifiers) else {
        inner_rc.borrow_mut().suppress_next_syschar = true;
        unsafe {
            MessageBeep(MB_OK);
        }
        return true;
    };

    let (hwnd, updated) = {
        let mut st = inner_rc.borrow_mut();
        st.recording = None;
        st.suppress_next_syschar = true;
        match slot {
            RecordingSlot::Capture => st.settings.capture_hotkey = combo,
            RecordingSlot::Scroll => st.settings.scroll_hotkey = combo,
        }
        (st.mark_dirty(), st.settings.clone())
    };

    invalidate_hwnd(hwnd);
    {
        let st = inner_rc.borrow();
        (st.on_change)(updated);
        (st.on_suspend_hotkeys)(false);
    }
    true
}

fn handle_target_click(inner_rc: &Rc<RefCell<SettingsInner>>, target: SettingsHitTarget) {
    match target {
        SettingsHitTarget::CaptureHotkey => {
            start_recording(inner_rc, RecordingSlot::Capture);
        }
        SettingsHitTarget::ScrollHotkey => {
            start_recording(inner_rc, RecordingSlot::Scroll);
        }
        SettingsHitTarget::DoneAction(idx) => {
            stop_recording(inner_rc);
            if let Some(&action) = DoneAction::ALL.get(idx) {
                let changed = {
                    let mut st = inner_rc.borrow_mut();
                    if st.settings.after_capture != action {
                        st.settings.after_capture = action;
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                };
                if let Some(h) = changed {
                    invalidate_hwnd(h);
                    emit_settings_change(inner_rc);
                }
            }
        }
        SettingsHitTarget::ImageFormat(idx) => {
            stop_recording(inner_rc);
            if let Some(&fmt) = ImageFormat::ALL.get(idx) {
                let changed = {
                    let mut st = inner_rc.borrow_mut();
                    if st.settings.image_format != fmt {
                        st.settings.image_format = fmt;
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                };
                if let Some(h) = changed {
                    invalidate_hwnd(h);
                    emit_settings_change(inner_rc);
                }
            }
        }
        SettingsHitTarget::SaveDirBox | SettingsHitTarget::BrowseSaveDir => {
            stop_recording(inner_rc);
            let (hwnd, current_dir) = {
                let st = inner_rc.borrow();
                (st.hwnd, st.settings.save_directory.clone())
            };
            if let Some(chosen) = pick_folder(hwnd, "选择截图保存位置", Some(&current_dir))
            {
                let h = {
                    let mut st = inner_rc.borrow_mut();
                    st.settings.save_directory = chosen;
                    st.mark_dirty()
                };
                invalidate_hwnd(h);
                emit_settings_change(inner_rc);
            }
        }
        SettingsHitTarget::ScrollMode(idx) => {
            stop_recording(inner_rc);
            if let Some(&mode) = ScrollMode::ALL.get(idx) {
                let changed = {
                    let mut st = inner_rc.borrow_mut();
                    if st.settings.scroll_mode != mode {
                        st.settings.scroll_mode = mode;
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                };
                if let Some(h) = changed {
                    invalidate_hwnd(h);
                    emit_settings_change(inner_rc);
                }
            }
        }
        SettingsHitTarget::AutostartToggle => {
            stop_recording(inner_rc);
            let (hwnd, next) = {
                let st = inner_rc.borrow();
                (st.hwnd, !st.settings.launch_at_login)
            };
            match set_launch_at_login(next) {
                Ok(()) => {
                    let h = {
                        let mut st = inner_rc.borrow_mut();
                        st.settings.launch_at_login = next;
                        st.mark_dirty()
                    };
                    invalidate_hwnd(h);
                    emit_settings_change(inner_rc);
                }
                Err(err) => {
                    let actual = is_launch_at_login_enabled();
                    let h = {
                        let mut st = inner_rc.borrow_mut();
                        st.settings.launch_at_login = actual;
                        st.mark_dirty()
                    };
                    invalidate_hwnd(h);
                    show_error(hwnd, "无法更新开机自启动", &err.to_string());
                }
            }
        }
    }
}

fn current_modifiers() -> Modifiers {
    let mut m = Modifiers::NONE;
    unsafe {
        if (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 {
            m.insert(Modifiers::CTRL);
        }
        if (GetKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 {
            m.insert(Modifiers::ALT);
        }
        if (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 {
            m.insert(Modifiers::SHIFT);
        }
        if (GetKeyState(VK_LWIN as i32) as u16 & 0x8000) != 0
            || (GetKeyState(VK_RWIN as i32) as u16 & 0x8000) != 0
        {
            m.insert(Modifiers::WIN);
        }
    }
    m
}

fn emit_settings_change(inner_rc: &Rc<RefCell<SettingsInner>>) {
    let updated = inner_rc.borrow().settings.clone();
    let st = inner_rc.borrow();
    (st.on_change)(updated);
}

fn register_settings_class() -> bool {
    let mut ok = true;
    REGISTER_SETTINGS_CLASS.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let cls = to_wide_null(SETTINGS_CLASS_NAME);
        let icon = load_window_icon();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon,
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: icon,
        };
        if RegisterClassExW(&wc) == 0 {
            ok = false;
        }
    });
    ok
}

fn create_ui_font(dip: f32, scale: f32, weight: i32) -> HFONT {
    let h = -dip_to_px(dip, scale, 11);
    let face = to_wide_null("Microsoft YaHei UI");
    unsafe {
        CreateFontW(
            h,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_SWISS) as u32,
            face.as_ptr(),
        )
    }
}

fn measure_single_line_width(hdc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let Ok(len) = i32::try_from(wide.len()) else {
        return 0;
    };
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe {
        let old = SelectObject(hdc, font as HGDIOBJ);
        DrawTextW(
            hdc,
            wide.as_ptr(),
            len,
            &mut rc,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        if !old.is_null() {
            SelectObject(hdc, old);
        }
    }
    (rc.right - rc.left).max(0)
}

fn draw_text_rect(hdc: HDC, font: HFONT, text: &str, rect: RectI, color: u32, flags: u32) {
    if text.is_empty() || rect.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let Ok(len) = i32::try_from(wide.len()) else {
        return;
    };
    let mut rc = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    unsafe {
        let old = SelectObject(hdc, font as HGDIOBJ);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        DrawTextW(hdc, wide.as_ptr(), len, &mut rc, flags);
        if !old.is_null() {
            SelectObject(hdc, old);
        }
    }
}

fn decode_lparam_point(lparam: LPARAM) -> PointI {
    let x = ((lparam & 0xFFFF) as u16 as i16) as i32;
    let y = (((lparam >> 16) & 0xFFFF) as u16 as i16) as i32;
    PointI::new(x, y)
}

const fn rgb_colorref(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Rc<RefCell<SettingsInner>>;
    if ctx_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let inner = Box::from_raw(ctx_ptr);
        let on_close = if let Ok(mut st) = inner.try_borrow_mut() {
            st.fonts.destroy();
            st.on_close.take()
        } else {
            None
        };
        if let Some(cb) = on_close {
            cb();
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let inner_rc = Rc::clone(&*ctx_ptr);

    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                if let Ok(mut st) = inner_rc.try_borrow_mut() {
                    if st.dirty {
                        st.redraw_surface();
                    }
                    st.surface.blit_to(hdc, 0, 0);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                if let Ok(st) = inner_rc.try_borrow() {
                    let cur = if st.hovered.is_some() {
                        st.cursor_hand
                    } else {
                        st.cursor_arrow
                    };
                    if !cur.is_null() {
                        SetCursor(cur);
                        return 1;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let pt = decode_lparam_point(lparam);
            let (needs_track, dirty_hwnd, cur) = {
                let mut st = inner_rc.borrow_mut();
                let needs_track = !st.tracking_mouse;
                if needs_track {
                    st.tracking_mouse = true;
                }
                let next_hover = st.layout.hit_test(pt);
                let dirty_hwnd = if next_hover != st.hovered {
                    st.hovered = next_hover;
                    Some(st.mark_dirty())
                } else {
                    None
                };
                let cur = if st.hovered.is_some() {
                    st.cursor_hand
                } else {
                    st.cursor_arrow
                };
                (needs_track, dirty_hwnd, cur)
            };
            if needs_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            if !cur.is_null() {
                SetCursor(cur);
            }
            if let Some(h) = dirty_hwnd {
                invalidate_hwnd(h);
            }
            0
        }
        WM_MOUSELEAVE => {
            let dirty_hwnd = {
                let mut st = inner_rc.borrow_mut();
                st.tracking_mouse = false;
                if st.hovered.take().is_some() || st.pressed.take().is_some() {
                    Some(st.mark_dirty())
                } else {
                    None
                }
            };
            if let Some(h) = dirty_hwnd {
                invalidate_hwnd(h);
            }
            0
        }
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            let pt = decode_lparam_point(lparam);
            let (hit, dirty_hwnd, cancel_rec) = {
                let mut st = inner_rc.borrow_mut();
                let hit = st.layout.hit_test(pt);
                let cancel_rec = st.recording.is_some()
                    && !matches!(
                        hit,
                        Some(SettingsHitTarget::CaptureHotkey | SettingsHitTarget::ScrollHotkey)
                    );
                st.hovered = hit;
                st.pressed = hit;
                (hit, st.mark_dirty(), cancel_rec)
            };
            if cancel_rec {
                stop_recording(&inner_rc);
            }
            if hit.is_some() {
                invalidate_hwnd(dirty_hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            let pt = decode_lparam_point(lparam);
            let (activated, dirty_hwnd) = {
                let mut st = inner_rc.borrow_mut();
                let released_on = st.layout.hit_test(pt);
                let prev_pressed = st.pressed.take();
                st.hovered = released_on;
                let activated = match (prev_pressed, released_on) {
                    (Some(a), Some(b)) if a == b => Some(a),
                    _ => None,
                };
                (activated, st.mark_dirty())
            };
            invalidate_hwnd(dirty_hwnd);
            if let Some(target) = activated {
                handle_target_click(&inner_rc, target);
            }
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if handle_recorded_key(&inner_rc, wparam as u32) {
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SYSCHAR | WM_CHAR => {
            let suppress = {
                let mut st = inner_rc.borrow_mut();
                st.recording.is_some() || std::mem::take(&mut st.suppress_next_syschar)
            };
            if suppress {
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                stop_recording(&inner_rc);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            stop_recording(&inner_rc);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            stop_recording(&inner_rc);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
