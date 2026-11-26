//! Native DPI-scaled Win32 settings window (`Segoe UI`):
//! interactive global hotkey recorders, done-action dropdown, image format dropdown,
//! save directory selector (`dialog::pick_folder`), scroll mode dropdown, and Windows startup toggle.

use std::cell::RefCell;
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;
use std::sync::Once;

use minishot_core::{DoneAction, ImageFormat, KeyCombo, Modifiers, ScrollMode, Settings};
use minishot_win_platform::autostart::{is_launch_at_login_enabled, set_launch_at_login};
use minishot_win_platform::dialog::{pick_folder, show_error};
use minishot_win_platform::dpi::{cursor_position_px, enumerate_monitors};
use minishot_win_platform::to_wide_null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, SetBkColor, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_SWISS, FW_NORMAL,
    FW_SEMIBOLD, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, IsWindow, LoadCursorW,
    RegisterClassExW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_PUSHBUTTON,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, ES_AUTOHSCROLL,
    ES_READONLY, GWLP_USERDATA, HMENU, IDC_ARROW, MB_OK, SW_RESTORE, SW_SHOW, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY, WM_KEYDOWN,
    WM_NCDESTROY, WM_SETFONT, WM_SYSCHAR, WM_SYSKEYDOWN, WNDCLASSEXW, WS_BORDER, WS_CAPTION,
    WS_CHILD, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

const SS_LEFT_STYLE: u32 = 0x0000;

#[link(name = "user32")]
extern "system" {
    fn MessageBeep(u_type: u32) -> i32;
}

use crate::common::{dip_to_px, is_modifier_vk};
use crate::tray::load_window_icon;

const SETTINGS_CLASS_NAME: &str = "MiniShotSettingsWindow";
static REGISTER_SETTINGS_CLASS: Once = Once::new();

const ID_BTN_CAPTURE_HK: usize = 301;
const ID_BTN_SCROLL_HK: usize = 302;
const ID_COMBO_DONE: usize = 303;
const ID_COMBO_FORMAT: usize = 304;
const ID_EDIT_SAVE_DIR: usize = 305;
const ID_BTN_BROWSE: usize = 306;
const ID_COMBO_SCROLL: usize = 307;
const ID_CHK_AUTOSTART: usize = 309;

const BST_UNCHECKED: usize = 0;
const BST_CHECKED: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotKeySlot {
    Capture,
    Scroll,
}

struct SettingsInner {
    hwnd: HWND,
    settings: Settings,
    recording: Option<HotKeySlot>,
    suppress_next_syschar: bool,
    btn_capture_hk: HWND,
    btn_scroll_hk: HWND,
    combo_done: HWND,
    combo_format: HWND,
    edit_save_dir: HWND,
    combo_scroll: HWND,
    lbl_scroll_hint: HWND,
    chk_autostart: HWND,
    font_regular: HFONT,
    font_header: HFONT,
    font_caption: HFONT,
    bg_brush: HBRUSH,
    on_change: Box<dyn Fn(Settings)>,
    on_suspend_hotkeys: Box<dyn Fn(bool)>,
    on_close: Option<Box<dyn FnOnce()>>,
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
        let client_w = dip_to_px(460.0, scale, 420);
        let client_h = dip_to_px(370.0, scale, 340);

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

        let font_regular = create_segoe_font(13.0, scale, FW_NORMAL as i32);
        let font_header = create_segoe_font(13.5, scale, FW_SEMIBOLD as i32);
        let font_caption = create_segoe_font(11.5, scale, FW_NORMAL as i32);
        let bg_brush = unsafe { CreateSolidBrush(rgb_colorref(246, 246, 248)) };

        let mut settings = current.clone();
        settings.launch_at_login = is_launch_at_login_enabled();

        let pad_x = dip_to_px(20.0, scale, 16);
        let label_w = dip_to_px(110.0, scale, 96);
        let ctrl_x = pad_x + label_w + dip_to_px(8.0, scale, 6);
        let ctrl_w = client_w - ctrl_x - pad_x;
        let row_h = dip_to_px(26.0, scale, 22);
        let row_step = dip_to_px(34.0, scale, 28);
        let header_h = dip_to_px(20.0, scale, 18);
        let section_gap = dip_to_px(14.0, scale, 10);
        let mut y = dip_to_px(16.0, scale, 12);

        // Section 1: 快捷键
        create_label(
            hwnd,
            "快捷键",
            pad_x,
            y,
            client_w - pad_x * 2,
            header_h,
            font_header,
        );
        y += header_h + dip_to_px(6.0, scale, 4);

        create_label(
            hwnd,
            "截图：",
            pad_x,
            y + dip_to_px(3.0, scale, 2),
            label_w,
            row_h,
            font_regular,
        );
        let btn_capture_hk = create_button(
            hwnd,
            &settings.capture_hotkey.display,
            ctrl_x,
            y,
            dip_to_px(170.0, scale, 140),
            row_h,
            ID_BTN_CAPTURE_HK,
            BS_PUSHBUTTON as u32 | WS_TABSTOP,
            font_regular,
        );
        y += row_step;

        create_label(
            hwnd,
            "长截图：",
            pad_x,
            y + dip_to_px(3.0, scale, 2),
            label_w,
            row_h,
            font_regular,
        );
        let btn_scroll_hk = create_button(
            hwnd,
            &settings.scroll_hotkey.display,
            ctrl_x,
            y,
            dip_to_px(170.0, scale, 140),
            row_h,
            ID_BTN_SCROLL_HK,
            BS_PUSHBUTTON as u32 | WS_TABSTOP,
            font_regular,
        );
        y += row_step + section_gap;

        // Section 2: 输出
        create_label(
            hwnd,
            "输出",
            pad_x,
            y,
            client_w - pad_x * 2,
            header_h,
            font_header,
        );
        y += header_h + dip_to_px(6.0, scale, 4);

        create_label(
            hwnd,
            "截图完成后：",
            pad_x,
            y + dip_to_px(3.0, scale, 2),
            label_w,
            row_h,
            font_regular,
        );
        let combo_done = create_combobox(
            hwnd,
            ctrl_x,
            y,
            ctrl_w,
            dip_to_px(160.0, scale, 120),
            ID_COMBO_DONE,
            font_regular,
        );
        for (i, action) in DoneAction::ALL.iter().enumerate() {
            add_combo_item(combo_done, action.title());
            if *action == settings.after_capture {
                select_combo_item(combo_done, i);
            }
        }
        y += row_step;

        create_label(
            hwnd,
            "图片格式：",
            pad_x,
            y + dip_to_px(3.0, scale, 2),
            label_w,
            row_h,
            font_regular,
        );
        let combo_format = create_combobox(
            hwnd,
            ctrl_x,
            y,
            dip_to_px(120.0, scale, 100),
            dip_to_px(120.0, scale, 100),
            ID_COMBO_FORMAT,
            font_regular,
        );
        for (i, fmt) in ImageFormat::ALL.iter().enumerate() {
            add_combo_item(combo_format, fmt.title());
            if *fmt == settings.image_format {
                select_combo_item(combo_format, i);
            }
        }
        y += row_step;

        create_label(
            hwnd,
            "保存位置：",
            pad_x,
            y + dip_to_px(3.0, scale, 2),
            label_w,
            row_h,
            font_regular,
        );
        let browse_w = dip_to_px(76.0, scale, 64);
        let edit_w = (ctrl_w - browse_w - dip_to_px(8.0, scale, 6)).max(80);
        let edit_save_dir = create_readonly_edit(
            hwnd,
            &settings.save_directory.to_string_lossy(),
            ctrl_x,
            y,
            edit_w,
            row_h,
            ID_EDIT_SAVE_DIR,
            font_regular,
        );
        let _btn_browse = create_button(
            hwnd,
            "浏览…",
            ctrl_x + edit_w + dip_to_px(8.0, scale, 6),
            y,
            browse_w,
            row_h,
            ID_BTN_BROWSE,
            BS_PUSHBUTTON as u32 | WS_TABSTOP,
            font_regular,
        );
        y += row_step + section_gap;

        // Section 3: 长截图
        create_label(
            hwnd,
            "长截图",
            pad_x,
            y,
            client_w - pad_x * 2,
            header_h,
            font_header,
        );
        y += header_h + dip_to_px(6.0, scale, 4);

        create_label(
            hwnd,
            "滚动方式：",
            pad_x,
            y + dip_to_px(3.0, scale, 2),
            label_w,
            row_h,
            font_regular,
        );
        let combo_scroll = create_combobox(
            hwnd,
            ctrl_x,
            y,
            dip_to_px(150.0, scale, 120),
            dip_to_px(120.0, scale, 100),
            ID_COMBO_SCROLL,
            font_regular,
        );
        for (i, mode) in ScrollMode::ALL.iter().enumerate() {
            add_combo_item(combo_scroll, mode.title());
            if *mode == settings.scroll_mode {
                select_combo_item(combo_scroll, i);
            }
        }
        y += row_step;

        let lbl_scroll_hint = create_label(
            hwnd,
            scroll_mode_hint(settings.scroll_mode),
            ctrl_x,
            y,
            ctrl_w,
            dip_to_px(28.0, scale, 24),
            font_caption,
        );
        y += dip_to_px(30.0, scale, 26) + dip_to_px(6.0, scale, 4);

        // Section 4: 通用
        let chk_autostart = create_button(
            hwnd,
            "开机自动启动 MiniShot",
            pad_x,
            y,
            client_w - pad_x * 2,
            row_h,
            ID_CHK_AUTOSTART,
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
            font_regular,
        );
        unsafe {
            SendMessageW(
                chk_autostart,
                BM_SETCHECK,
                if settings.launch_at_login {
                    BST_CHECKED
                } else {
                    BST_UNCHECKED
                },
                0,
            );
        }

        let inner = Rc::new(RefCell::new(SettingsInner {
            hwnd,
            settings,
            recording: None,
            suppress_next_syschar: false,
            btn_capture_hk,
            btn_scroll_hk,
            combo_done,
            combo_format,
            edit_save_dir,
            combo_scroll,
            lbl_scroll_hint,
            chk_autostart,
            font_regular,
            font_header,
            font_caption,
            bg_brush,
            on_change,
            on_suspend_hotkeys,
            on_close: Some(on_close),
        }));

        let ctx_ptr = Box::into_raw(Box::new(Rc::clone(&inner)));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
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

fn pick_monitor_for_settings() -> (minishot_core::RectI, f32) {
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
    (minishot_core::RectI::new(0, 0, 1920, 1040), 1.0)
}

fn stop_recording(inner_rc: &Rc<RefCell<SettingsInner>>) {
    let restore = {
        let mut st = inner_rc.borrow_mut();
        st.suppress_next_syschar = false;
        st.recording.take().map(|slot| match slot {
            HotKeySlot::Capture => (
                st.btn_capture_hk,
                st.settings.capture_hotkey.display.clone(),
            ),
            HotKeySlot::Scroll => (st.btn_scroll_hk, st.settings.scroll_hotkey.display.clone()),
        })
    };
    if let Some((btn_hwnd, display)) = restore {
        set_window_text(btn_hwnd, &display);
        let st = inner_rc.borrow();
        (st.on_suspend_hotkeys)(false);
    }
}

fn start_recording(inner_rc: &Rc<RefCell<SettingsInner>>, slot: HotKeySlot) {
    let action = {
        let mut st = inner_rc.borrow_mut();
        if st.recording == Some(slot) {
            None
        } else {
            let already_suspended = st.recording.is_some();
            let prev_restore = st.recording.map(|prev| match prev {
                HotKeySlot::Capture => (
                    st.btn_capture_hk,
                    st.settings.capture_hotkey.display.clone(),
                ),
                HotKeySlot::Scroll => (st.btn_scroll_hk, st.settings.scroll_hotkey.display.clone()),
            });
            st.recording = Some(slot);
            let target_btn = match slot {
                HotKeySlot::Capture => st.btn_capture_hk,
                HotKeySlot::Scroll => st.btn_scroll_hk,
            };
            Some((!already_suspended, st.hwnd, prev_restore, target_btn))
        }
    };

    let Some((should_suspend, hwnd, prev_restore, target_btn)) = action else {
        stop_recording(inner_rc);
        return;
    };

    if let Some((btn_hwnd, display)) = prev_restore {
        set_window_text(btn_hwnd, &display);
    }
    set_window_text(target_btn, "请按下快捷键…");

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

    let (btn_hwnd, display, updated) = {
        let mut st = inner_rc.borrow_mut();
        st.recording = None;
        // Suppress the trailing WM_SYSCHAR / WM_CHAR queued by TranslateMessage for Alt+<key>.
        st.suppress_next_syschar = true;
        let display = combo.display.clone();
        let btn_hwnd = match slot {
            HotKeySlot::Capture => {
                st.settings.capture_hotkey = combo;
                st.btn_capture_hk
            }
            HotKeySlot::Scroll => {
                st.settings.scroll_hotkey = combo;
                st.btn_scroll_hk
            }
        };
        (btn_hwnd, display, st.settings.clone())
    };

    set_window_text(btn_hwnd, &display);

    // Emit updated settings first, then resume global hotkeys with the updated combination.
    {
        let st = inner_rc.borrow();
        (st.on_change)(updated);
        (st.on_suspend_hotkeys)(false);
    }
    true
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
            hbrBackground: CreateSolidBrush(rgb_colorref(246, 246, 248)),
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

fn create_segoe_font(dip: f32, scale: f32, weight: i32) -> HFONT {
    let h = -dip_to_px(dip, scale, 11);
    let face = to_wide_null("Segoe UI");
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

fn create_label(parent: HWND, text: &str, x: i32, y: i32, w: i32, h: i32, font: HFONT) -> HWND {
    let cls = to_wide_null("STATIC");
    let wide = to_wide_null(text);
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            wide.as_ptr(),
            WS_CHILD | WS_VISIBLE | SS_LEFT_STYLE,
            x,
            y,
            w,
            h,
            parent,
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        if !hwnd.is_null() && !font.is_null() {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        }
        hwnd
    }
}

#[allow(clippy::too_many_arguments)]
fn create_button(
    parent: HWND,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    extra_style: u32,
    font: HFONT,
) -> HWND {
    let cls = to_wide_null("BUTTON");
    let wide = to_wide_null(text);
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            wide.as_ptr(),
            WS_CHILD | WS_VISIBLE | extra_style,
            x,
            y,
            w,
            h,
            parent,
            id as HMENU,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        if !hwnd.is_null() && !font.is_null() {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        }
        hwnd
    }
}

fn create_combobox(
    parent: HWND,
    x: i32,
    y: i32,
    w: i32,
    drop_h: i32,
    id: usize,
    font: HFONT,
) -> HWND {
    let cls = to_wide_null("COMBOBOX");
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
            x,
            y,
            w,
            drop_h,
            parent,
            id as HMENU,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        if !hwnd.is_null() && !font.is_null() {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        }
        hwnd
    }
}

#[allow(clippy::too_many_arguments)]
fn create_readonly_edit(
    parent: HWND,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    font: HFONT,
) -> HWND {
    let cls = to_wide_null("EDIT");
    let wide = to_wide_null(text);
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            wide.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_BORDER | ES_READONLY as u32 | ES_AUTOHSCROLL as u32,
            x,
            y,
            w,
            h,
            parent,
            id as HMENU,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        if !hwnd.is_null() && !font.is_null() {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        }
        hwnd
    }
}

fn add_combo_item(combo: HWND, label: &str) {
    let wide = to_wide_null(label);
    unsafe {
        SendMessageW(combo, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
    }
}

fn select_combo_item(combo: HWND, index: usize) {
    unsafe {
        SendMessageW(combo, CB_SETCURSEL, index, 0);
    }
}

fn set_window_text(hwnd: HWND, text: &str) {
    let wide = to_wide_null(text);
    unsafe {
        SetWindowTextW(hwnd, wide.as_ptr());
    }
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
            for f in [st.font_regular, st.font_header, st.font_caption] {
                if !f.is_null() {
                    DeleteObject(f as HGDIOBJ);
                }
            }
            if !st.bg_brush.is_null() {
                DeleteObject(st.bg_brush as HGDIOBJ);
            }
            st.font_regular = ptr::null_mut();
            st.font_header = ptr::null_mut();
            st.font_caption = ptr::null_mut();
            st.bg_brush = ptr::null_mut();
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
        WM_CTLCOLORSTATIC => {
            if let Ok(st) = inner_rc.try_borrow() {
                let hdc = wparam as HDC;
                let ctrl = lparam as HWND;
                SetBkMode(hdc, TRANSPARENT as i32);
                SetBkColor(hdc, rgb_colorref(246, 246, 248));
                if ctrl == st.lbl_scroll_hint {
                    SetTextColor(hdc, rgb_colorref(102, 102, 110));
                } else {
                    SetTextColor(hdc, rgb_colorref(28, 28, 32));
                }
                return st.bg_brush as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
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
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            match (id, code) {
                (ID_BTN_CAPTURE_HK, BN_CLICKED) => {
                    start_recording(&inner_rc, HotKeySlot::Capture);
                }
                (ID_BTN_SCROLL_HK, BN_CLICKED) => {
                    start_recording(&inner_rc, HotKeySlot::Scroll);
                }
                (ID_COMBO_DONE, CBN_SELCHANGE) => {
                    stop_recording(&inner_rc);
                    let combo = inner_rc.borrow().combo_done;
                    let idx = SendMessageW(combo, CB_GETCURSEL, 0, 0);
                    if idx >= 0 && (idx as usize) < DoneAction::ALL.len() {
                        inner_rc.borrow_mut().settings.after_capture =
                            DoneAction::ALL[idx as usize];
                        emit_settings_change(&inner_rc);
                    }
                }
                (ID_COMBO_FORMAT, CBN_SELCHANGE) => {
                    stop_recording(&inner_rc);
                    let combo = inner_rc.borrow().combo_format;
                    let idx = SendMessageW(combo, CB_GETCURSEL, 0, 0);
                    if idx >= 0 && (idx as usize) < ImageFormat::ALL.len() {
                        inner_rc.borrow_mut().settings.image_format =
                            ImageFormat::ALL[idx as usize];
                        emit_settings_change(&inner_rc);
                    }
                }
                (ID_BTN_BROWSE, BN_CLICKED) => {
                    stop_recording(&inner_rc);
                    // Drop RefCell borrow before running modal folder picker.
                    let (current_dir, edit_hwnd) = {
                        let st = inner_rc.borrow();
                        (st.settings.save_directory.clone(), st.edit_save_dir)
                    };
                    if let Some(chosen) = pick_folder(hwnd, "选择截图保存位置", Some(&current_dir))
                    {
                        let text = chosen.to_string_lossy().into_owned();
                        inner_rc.borrow_mut().settings.save_directory = chosen;
                        set_window_text(edit_hwnd, &text);
                        emit_settings_change(&inner_rc);
                    }
                }
                (ID_COMBO_SCROLL, CBN_SELCHANGE) => {
                    stop_recording(&inner_rc);
                    let combo = inner_rc.borrow().combo_scroll;
                    let idx = SendMessageW(combo, CB_GETCURSEL, 0, 0);
                    if idx >= 0 && (idx as usize) < ScrollMode::ALL.len() {
                        let mode = ScrollMode::ALL[idx as usize];
                        let hint_hwnd = {
                            let mut st = inner_rc.borrow_mut();
                            st.settings.scroll_mode = mode;
                            st.lbl_scroll_hint
                        };
                        set_window_text(hint_hwnd, scroll_mode_hint(mode));
                        emit_settings_change(&inner_rc);
                    }
                }
                (ID_CHK_AUTOSTART, BN_CLICKED) => {
                    stop_recording(&inner_rc);
                    let chk_hwnd = inner_rc.borrow().chk_autostart;
                    let checked = SendMessageW(chk_hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED;
                    match set_launch_at_login(checked) {
                        Ok(()) => {
                            inner_rc.borrow_mut().settings.launch_at_login = checked;
                            emit_settings_change(&inner_rc);
                        }
                        Err(err) => {
                            let actual = is_launch_at_login_enabled();
                            SendMessageW(
                                chk_hwnd,
                                BM_SETCHECK,
                                if actual { BST_CHECKED } else { BST_UNCHECKED },
                                0,
                            );
                            show_error(hwnd, "无法更新开机自启动", &err.to_string());
                        }
                    }
                }
                _ => {}
            }
            0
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
