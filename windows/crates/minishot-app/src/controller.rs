//! Top-level application lifecycle, hidden message window, global hotkey dispatch,
//! tray menu commands, and capture → overlay / scroll → editor / export state machine.

use std::cell::RefCell;
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;

use minishot_canvas::{MonitorInfo, OverlayMode, OverlayOutcome};
use minishot_core::exporter::save_to_directory;
use minishot_core::{ExportAction, RgbaImage, Settings};
use minishot_win_platform::autostart::is_launch_at_login_enabled;
use minishot_win_platform::clipboard::copy_image;
use minishot_win_platform::dialog::show_error;
use minishot_win_platform::dpi::{enable_per_monitor_dpi_awareness, enumerate_monitors};
use minishot_win_platform::focus::{restore_foreground, save_foreground, SavedFocus};
use minishot_win_platform::hotkeys::{
    register_hotkey, unregister_hotkey, HOTKEY_ID_CAPTURE, HOTKEY_ID_SCROLL, HOTKEY_ID_SCROLL_ESC,
};
use minishot_win_platform::single_instance::{SingleInstanceGuard, DEFAULT_MUTEX_NAME};
use minishot_win_platform::to_wide_null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_STANDARD_CLASSES, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, IsDialogMessageW, KillTimer, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SetTimer, SetWindowLongPtrW, TranslateMessage,
    GWLP_USERDATA, MSG, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::editor_window::EditorWindowHost;
use crate::overlay_window::OverlayHost;
use crate::scroll_session::{ScrollResult, ScrollSessionHost};
use crate::settings_window::SettingsWindowHost;
use crate::tray::{TrayAction, TrayIcon, WM_TRAY_ICON};

const MSG_WINDOW_CLASS: &str = "MiniShotMessageWindow";
const TIMER_DELAYED_CAPTURE: usize = 1;
const MENU_CAPTURE_DELAY_MS: u64 = 300;

const WM_APP_OVERLAY_DONE: u32 = WM_APP + 2;
const WM_APP_SCROLL_DONE: u32 = WM_APP + 3;
const WM_APP_EDITOR_EXPORT: u32 = WM_APP + 4;
const WM_APP_EDITOR_CLOSED: u32 = WM_APP + 5;
const WM_APP_SETTINGS_CHANGED: u32 = WM_APP + 6;
const WM_APP_SUSPEND_HOTKEYS: u32 = WM_APP + 7;

struct EditorExportPayload {
    image: RgbaImage,
    scale: f32,
    action: ExportAction,
}

/// Entrypoint invoked from `main()` on Windows.
pub fn run_app() {
    enable_per_monitor_dpi_awareness();
    init_common_controls();

    // Ensure only one MiniShot instance runs per user session.
    let single_instance = match SingleInstanceGuard::acquire(DEFAULT_MUTEX_NAME) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => return,
        Err(_) => None,
    };

    let mut settings = Settings::load();
    settings.launch_at_login = is_launch_at_login_enabled();

    let message_hwnd = match create_message_window() {
        Some(hwnd) => hwnd,
        None => return,
    };

    let taskbar_created_msg = unsafe {
        let name = to_wide_null("TaskbarCreated");
        RegisterWindowMessageW(name.as_ptr())
    };

    let tray = TrayIcon::install(message_hwnd);

    let controller = Rc::new(RefCell::new(AppController {
        message_hwnd,
        taskbar_created_msg,
        settings,
        tray,
        overlay: None,
        scroll_session: None,
        editors: Vec::new(),
        settings_window: None,
        previous_focus: None,
        single_instance,
        pending_capture_scroll: None,
        hotkeys_suspended: false,
        tray_menu_open: false,
    }));

    controller.borrow().register_hotkeys();

    let raw_ctrl = Box::into_raw(Box::new(Rc::clone(&controller)));
    unsafe {
        SetWindowLongPtrW(message_hwnd, GWLP_USERDATA, raw_ctrl as isize);
    }

    // Standard Win32 message loop with dialog keyboard navigation when Settings is open and idle.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
        let dialog_hwnd = controller.borrow().active_settings_dialog_hwnd();
        let handled = dialog_hwnd.is_some_and(|dlg| unsafe { IsDialogMessageW(dlg, &msg) } != 0);
        if !handled {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    // Clean shutdown: tear down hotkeys, active windows, tray icon, and hidden message window.
    shutdown_controller(&controller);
    unsafe {
        let ptr = GetWindowLongPtrW(message_hwnd, GWLP_USERDATA) as *mut Rc<RefCell<AppController>>;
        if !ptr.is_null() {
            SetWindowLongPtrW(message_hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
        }
        DestroyWindow(message_hwnd);
    }
}

pub struct AppController {
    pub message_hwnd: HWND,
    taskbar_created_msg: u32,
    pub settings: Settings,
    pub tray: Option<TrayIcon>,
    pub overlay: Option<OverlayHost>,
    pub scroll_session: Option<ScrollSessionHost>,
    pub editors: Vec<EditorWindowHost>,
    pub settings_window: Option<SettingsWindowHost>,
    pub previous_focus: Option<SavedFocus>,
    pub single_instance: Option<SingleInstanceGuard>,
    pending_capture_scroll: Option<bool>,
    hotkeys_suspended: bool,
    tray_menu_open: bool,
}

impl AppController {
    pub fn is_busy(&self) -> bool {
        self.pending_capture_scroll.is_some()
            || self.overlay.is_some()
            || self.scroll_session.is_some()
    }

    /// Starts a normal or scrolling capture, optionally delaying `delay_ms` so menus close first.
    pub fn start_capture(&mut self, scroll: bool, delay_ms: u64) {
        if self.is_busy() {
            return;
        }
        self.previous_focus = Some(save_foreground());
        if delay_ms > 0 {
            self.pending_capture_scroll = Some(scroll);
            unsafe {
                SetTimer(
                    self.message_hwnd,
                    TIMER_DELAYED_CAPTURE,
                    delay_ms as u32,
                    None,
                );
            }
        } else {
            self.launch_overlay(scroll);
        }
    }

    fn launch_overlay(&mut self, scroll: bool) {
        let mode = if scroll {
            OverlayMode::Scroll
        } else {
            OverlayMode::Normal
        };
        let msg_hwnd = self.message_hwnd;
        let on_finish: Box<dyn FnOnce(OverlayOutcome)> = Box::new(move |outcome| {
            post_boxed(msg_hwnd, WM_APP_OVERLAY_DONE, outcome);
        });

        match OverlayHost::start(msg_hwnd, mode, on_finish) {
            Ok(host) => {
                self.overlay = Some(host);
            }
            Err(err) => {
                self.restore_previous_focus();
                show_error(ptr::null_mut(), "截图失败", &err.to_string());
            }
        }
    }

    fn handle_overlay_finished(&mut self, outcome: OverlayOutcome) {
        let prev_overlay = self.overlay.take();
        match outcome {
            OverlayOutcome::Cancel => {
                drop(prev_overlay);
                self.restore_previous_focus();
            }
            OverlayOutcome::Image {
                image,
                scale,
                action,
            } => {
                drop(prev_overlay);
                self.export_image(&image, scale, action);
                self.restore_previous_focus();
            }
            OverlayOutcome::Scroll {
                monitor_index,
                selection_px,
                ..
            } => {
                let monitor = prev_overlay
                    .as_ref()
                    .and_then(|o| o.monitor_info(monitor_index))
                    .or_else(|| {
                        enumerate_monitors()
                            .ok()
                            .and_then(|list| list.into_iter().nth(monitor_index))
                    });
                drop(prev_overlay);

                // Restore focus to the target application before scrolling begins.
                self.restore_previous_focus();

                if let Some(info) = monitor {
                    self.start_scroll(info, selection_px);
                } else {
                    show_error(ptr::null_mut(), "长截图失败", "无法确定目标显示器。");
                }
            }
        }
    }

    fn start_scroll(&mut self, monitor: MonitorInfo, selection_px: minishot_core::RectI) {
        let msg_hwnd = self.message_hwnd;
        let on_finish: Box<dyn FnOnce(Option<ScrollResult>)> = Box::new(move |result| {
            post_boxed(msg_hwnd, WM_APP_SCROLL_DONE, result);
        });
        match ScrollSessionHost::start(
            msg_hwnd,
            monitor,
            selection_px,
            self.settings.scroll_mode,
            on_finish,
        ) {
            Ok(session) => {
                self.scroll_session = Some(session);
            }
            Err(err) => {
                show_error(ptr::null_mut(), "长截图失败", &err.to_string());
            }
        }
    }

    fn handle_scroll_finished(&mut self, result: Option<ScrollResult>) {
        self.scroll_session = None;
        if let Some(ScrollResult { image, scale }) = result {
            let msg_hwnd = self.message_hwnd;
            let on_export: Box<dyn Fn(RgbaImage, f32, ExportAction)> =
                Box::new(move |img, sc, action| {
                    post_boxed(
                        msg_hwnd,
                        WM_APP_EDITOR_EXPORT,
                        EditorExportPayload {
                            image: img,
                            scale: sc,
                            action,
                        },
                    );
                });
            let on_close: Box<dyn FnOnce(HWND)> = Box::new(move |closed_hwnd| unsafe {
                PostMessageW(msg_hwnd, WM_APP_EDITOR_CLOSED, closed_hwnd as WPARAM, 0);
            });
            if let Some(editor) = EditorWindowHost::open(image, scale, on_export, on_close) {
                self.editors.push(editor);
            }
        }
    }

    pub fn export_image(&self, image: &RgbaImage, scale: f32, action: ExportAction) {
        if self.settings.should_copy(action) {
            if let Err(err) = copy_image(image, scale) {
                show_error(ptr::null_mut(), "复制到剪贴板失败", &err.to_string());
            }
        }
        if self.settings.should_save(action) {
            if let Err(err) = save_to_directory(
                image,
                scale,
                &self.settings.save_directory,
                self.settings.image_format,
            ) {
                show_error(ptr::null_mut(), "保存截图失败", &err.to_string());
            }
        }
    }

    pub fn register_hotkeys(&self) {
        unregister_hotkey(self.message_hwnd, HOTKEY_ID_CAPTURE);
        unregister_hotkey(self.message_hwnd, HOTKEY_ID_SCROLL);
        if self.hotkeys_suspended {
            return;
        }
        let _ = register_hotkey(
            self.message_hwnd,
            HOTKEY_ID_CAPTURE,
            &self.settings.capture_hotkey,
        );
        let _ = register_hotkey(
            self.message_hwnd,
            HOTKEY_ID_SCROLL,
            &self.settings.scroll_hotkey,
        );
    }

    pub fn suspend_hotkeys(&self) {
        unregister_hotkey(self.message_hwnd, HOTKEY_ID_CAPTURE);
        unregister_hotkey(self.message_hwnd, HOTKEY_ID_SCROLL);
    }

    pub fn open_settings(&mut self) {
        if let Some(existing) = &self.settings_window {
            if existing.is_open() {
                existing.focus();
                return;
            }
        }
        self.settings_window = None;

        let msg_hwnd = self.message_hwnd;
        let on_change: Box<dyn Fn(Settings)> = Box::new(move |updated| {
            post_boxed(msg_hwnd, WM_APP_SETTINGS_CHANGED, updated);
        });
        let on_suspend: Box<dyn Fn(bool)> = Box::new(move |suspend| unsafe {
            PostMessageW(
                msg_hwnd,
                WM_APP_SUSPEND_HOTKEYS,
                usize::from(suspend),
                0,
            );
        });
        self.settings_window =
            SettingsWindowHost::open_or_focus(msg_hwnd, &self.settings, on_change, on_suspend);
    }

    fn active_settings_dialog_hwnd(&self) -> Option<HWND> {
        let win = self.settings_window.as_ref()?;
        if win.is_open() && !win.is_recording() {
            Some(win.hwnd())
        } else {
            None
        }
    }

    fn restore_previous_focus(&mut self) {
        if let Some(saved) = self.previous_focus.take() {
            restore_foreground(saved);
        }
    }
}

fn shutdown_controller(ctrl_rc: &Rc<RefCell<AppController>>) {
    let (overlay, scroll, editors, settings_win, tray, single_instance, msg_hwnd) = {
        let mut ctrl = ctrl_rc.borrow_mut();
        ctrl.suspend_hotkeys();
        unregister_hotkey(ctrl.message_hwnd, HOTKEY_ID_SCROLL_ESC);
        let overlay = ctrl.overlay.take();
        let scroll = ctrl.scroll_session.take();
        let editors = std::mem::take(&mut ctrl.editors);
        let settings_win = ctrl.settings_window.take();
        let tray = ctrl.tray.take();
        let single_instance = ctrl.single_instance.take();
        (
            overlay,
            scroll,
            editors,
            settings_win,
            tray,
            single_instance,
            ctrl.message_hwnd,
        )
    };
    unsafe {
        KillTimer(msg_hwnd, TIMER_DELAYED_CAPTURE);
    }
    if let Some(mut o) = overlay {
        o.close();
    }
    if let Some(mut s) = scroll {
        s.finish(true);
    }
    for mut ed in editors {
        ed.close();
    }
    if let Some(mut sw) = settings_win {
        sw.close();
    }
    if let Some(mut t) = tray {
        t.remove();
    }
    drop(single_instance);
}

fn init_common_controls() {
    let icc = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_STANDARD_CLASSES | ICC_WIN95_CLASSES,
    };
    unsafe {
        InitCommonControlsEx(&icc);
    }
}

fn create_message_window() -> Option<HWND> {
    let cls = to_wide_null(MSG_WINDOW_CLASS);
    let title = to_wide_null("MiniShot");
    unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(message_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }
}

fn post_boxed<T>(hwnd: HWND, msg: u32, value: T) {
    let raw = Box::into_raw(Box::new(value));
    let ok = unsafe { PostMessageW(hwnd, msg, 0, raw as LPARAM) };
    if ok == 0 {
        unsafe {
            drop(Box::from_raw(raw));
        }
    }
}

unsafe fn take_boxed<T>(lparam: LPARAM) -> Option<Box<T>> {
    let raw = lparam as *mut T;
    if raw.is_null() {
        None
    } else {
        Some(Box::from_raw(raw))
    }
}

unsafe extern "system" fn message_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Rc<RefCell<AppController>>;
    if ctx_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ctrl_rc = Rc::clone(&*ctx_ptr);

    // Handle Explorer restart broadcast so the tray icon reappears automatically.
    let taskbar_msg = ctrl_rc
        .try_borrow()
        .map(|c| c.taskbar_created_msg)
        .unwrap_or(0);
    if taskbar_msg != 0 && msg == taskbar_msg {
        if let Ok(mut ctrl) = ctrl_rc.try_borrow_mut() {
            if let Some(tray) = &mut ctrl.tray {
                tray.reinstall();
            }
        }
        return 0;
    }

    match msg {
        WM_TRAY_ICON => {
            let mouse_msg = (lparam & 0xFFFF) as u32;
            if matches!(mouse_msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU) {
                // Temporarily take `TrayIcon` out so the controller RefCell is NEVER held
                // across `TrackPopupMenuEx`'s modal message pump.
                let menu_ctx = {
                    let mut ctrl = ctrl_rc.borrow_mut();
                    if ctrl.tray_menu_open {
                        None
                    } else {
                        ctrl.tray_menu_open = true;
                        let tray = ctrl.tray.take();
                        let settings = ctrl.settings.clone();
                        Some((tray, settings))
                    }
                };

                if let Some((tray_opt, settings)) = menu_ctx {
                    let chosen = tray_opt
                        .as_ref()
                        .and_then(|t| t.show_context_menu(&settings));
                    {
                        let mut ctrl = ctrl_rc.borrow_mut();
                        ctrl.tray = tray_opt;
                        ctrl.tray_menu_open = false;
                    }
                    if let Some(action) = chosen {
                        match action {
                            TrayAction::Capture => {
                                ctrl_rc
                                    .borrow_mut()
                                    .start_capture(false, MENU_CAPTURE_DELAY_MS);
                            }
                            TrayAction::ScrollCapture => {
                                ctrl_rc
                                    .borrow_mut()
                                    .start_capture(true, MENU_CAPTURE_DELAY_MS);
                            }
                            TrayAction::Settings => {
                                ctrl_rc.borrow_mut().open_settings();
                            }
                            TrayAction::Quit => {
                                PostQuitMessage(0);
                            }
                        }
                    }
                }
            }
            0
        }
        WM_HOTKEY => {
            let id = wparam as i32;
            match id {
                HOTKEY_ID_CAPTURE => {
                    ctrl_rc.borrow_mut().start_capture(false, 0);
                }
                HOTKEY_ID_SCROLL => {
                    ctrl_rc.borrow_mut().start_capture(true, 0);
                }
                HOTKEY_ID_SCROLL_ESC => {
                    // Stop scrolling and open the editor with stitched content (matching macOS
                    // ScrollSession.swift; returns None if no frame has been stitched yet).
                    let mut session = ctrl_rc.borrow_mut().scroll_session.take();
                    if let Some(ref mut s) = session {
                        s.finish(false);
                    }
                }
                _ => {}
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_DELAYED_CAPTURE {
                KillTimer(hwnd, TIMER_DELAYED_CAPTURE);
                let scroll = ctrl_rc.borrow_mut().pending_capture_scroll.take();
                if let Some(is_scroll) = scroll {
                    ctrl_rc.borrow_mut().launch_overlay(is_scroll);
                }
            }
            0
        }
        WM_APP_OVERLAY_DONE => {
            if let Some(outcome) = take_boxed::<OverlayOutcome>(lparam) {
                ctrl_rc.borrow_mut().handle_overlay_finished(*outcome);
            }
            0
        }
        WM_APP_SCROLL_DONE => {
            if let Some(result) = take_boxed::<Option<ScrollResult>>(lparam) {
                ctrl_rc.borrow_mut().handle_scroll_finished(*result);
            }
            0
        }
        WM_APP_EDITOR_EXPORT => {
            if let Some(payload) = take_boxed::<EditorExportPayload>(lparam) {
                ctrl_rc
                    .borrow()
                    .export_image(&payload.image, payload.scale, payload.action);
            }
            0
        }
        WM_APP_EDITOR_CLOSED => {
            let closed_hwnd = wparam as HWND;
            ctrl_rc
                .borrow_mut()
                .editors
                .retain(|ed| ed.hwnd() != closed_hwnd);
            0
        }
        WM_APP_SETTINGS_CHANGED => {
            if let Some(updated) = take_boxed::<Settings>(lparam) {
                let mut ctrl = ctrl_rc.borrow_mut();
                ctrl.settings = *updated;
                let _ = ctrl.settings.save();
                ctrl.register_hotkeys();
            }
            0
        }
        WM_APP_SUSPEND_HOTKEYS => {
            let suspend = wparam != 0;
            let mut ctrl = ctrl_rc.borrow_mut();
            ctrl.hotkeys_suspended = suspend;
            if suspend {
                ctrl.suspend_hotkeys();
            } else {
                ctrl.register_hotkeys();
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
