//! Fullscreen borderless topmost per-monitor overlay windows hosting `OverlayState`,
//! DIB rendering, keyboard/mouse input, and native Win32 multiline `EDIT` box for IME text input.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;
use std::sync::Once;

use minishot_canvas::{
    AnnotationColor, MonitorInfo, OverlayCommand, OverlayCursor, OverlayKey, OverlayMode,
    OverlayOutcome, OverlayPhase, OverlayState, Renderer, TextRasterizer, TEXT_SIZES,
};
use minishot_core::{PointF, RectF};
use minishot_win_platform::capture::freeze_all_monitors;
use minishot_win_platform::clipboard::copy_text;
use minishot_win_platform::dpi::cursor_position_px;
use minishot_win_platform::text_gdi::GdiTextRasterizer;
use minishot_win_platform::windows_enum::visible_windows_excluding_self;
use minishot_win_platform::{to_wide_null, PlatformError};
use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CS_DBLCLKS, EN_CHANGE, GWLP_USERDATA, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND,
    IDC_IBEAM, IDC_SIZEALL, MB_OK, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOW,
    SW_SHOWNOACTIVATE, WM_CAPTURECHANGED, WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const MK_SHIFT_FLAG: usize = 0x0004;

#[link(name = "user32")]
extern "system" {
    fn MessageBeep(u_type: u32) -> i32;
}

use crate::common::vk_to_overlay_key;
use crate::dib::DibSurface;
use crate::inline_edit::{
    apply_ctlcolor, InlineTextEditor, WM_INLINE_EDIT_COMMIT, WM_INLINE_EDIT_REPAINT_BG,
};

const OVERLAY_CLASS_NAME: &str = "MiniShotOverlayWindow";
static REGISTER_OVERLAY_CLASS: Once = Once::new();

struct MonitorOverlayWindow {
    hwnd: HWND,
    scale: f32,
    pixmap: Pixmap,
    surface: DibSurface,
    dirty: bool,
}

struct OverlaySessionInner {
    state: OverlayState,
    text_rasterizer: GdiTextRasterizer,
    windows: Vec<MonitorOverlayWindow>,
    inline_edit: Option<InlineTextEditor>,
    edit_color: Rc<Cell<Option<AnnotationColor>>>,
    on_finish: Option<Box<dyn FnOnce(OverlayOutcome)>>,
    finished: bool,
    left_down: bool,
    current_cursor: OverlayCursor,
}

struct WindowContext {
    monitor_index: usize,
    session: Rc<RefCell<OverlaySessionInner>>,
    edit_color: Rc<Cell<Option<AnnotationColor>>>,
}

pub struct OverlayHost {
    session: Rc<RefCell<OverlaySessionInner>>,
    monitor_infos: Vec<MonitorInfo>,
}

impl OverlayHost {
    /// Launches fullscreen overlay windows for all monitors and invokes `on_finish` when done.
    pub fn start(
        _owner_hwnd: HWND,
        mode: OverlayMode,
        on_finish: Box<dyn FnOnce(OverlayOutcome)>,
    ) -> Result<Self, PlatformError> {
        let frozen_monitors = freeze_all_monitors()?;
        if frozen_monitors.is_empty() {
            return Err(PlatformError::Capture(
                "no active monitors found".to_string(),
            ));
        }
        let monitor_infos: Vec<MonitorInfo> = frozen_monitors.iter().map(|m| m.info).collect();
        let windows_list = visible_windows_excluding_self();

        register_overlay_class()?;

        let edit_color = Rc::new(Cell::new(None));
        let state = OverlayState::new(mode, frozen_monitors, windows_list);
        let session = Rc::new(RefCell::new(OverlaySessionInner {
            state,
            text_rasterizer: GdiTextRasterizer,
            windows: Vec::with_capacity(monitor_infos.len()),
            inline_edit: None,
            edit_color: Rc::clone(&edit_color),
            on_finish: Some(on_finish),
            finished: false,
            left_down: false,
            current_cursor: OverlayCursor::Crosshair,
        }));

        let class_name = to_wide_null(OVERLAY_CLASS_NAME);
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

        let mut created_windows = Vec::with_capacity(monitor_infos.len());
        for (idx, info) in monitor_infos.iter().enumerate() {
            let r = info.bounds_px;
            let w_u32 = u32::try_from(r.width).unwrap_or(0);
            let h_u32 = u32::try_from(r.height).unwrap_or(0);
            let Some(pixmap) = Pixmap::new(w_u32, h_u32) else {
                destroy_hwnds(
                    created_windows
                        .into_iter()
                        .map(|w: MonitorOverlayWindow| w.hwnd),
                );
                return Err(PlatformError::Capture(
                    "failed to allocate overlay pixmap".to_string(),
                ));
            };
            let Some(surface) = DibSurface::new(w_u32, h_u32) else {
                destroy_hwnds(
                    created_windows
                        .into_iter()
                        .map(|w: MonitorOverlayWindow| w.hwnd),
                );
                return Err(PlatformError::Capture(
                    "failed to allocate overlay DIB surface".to_string(),
                ));
            };

            let ctx = Box::new(WindowContext {
                monitor_index: idx,
                session: Rc::clone(&session),
                edit_color: Rc::clone(&edit_color),
            });
            let ctx_ptr = Box::into_raw(ctx);

            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    class_name.as_ptr(),
                    ptr::null(),
                    WS_POPUP,
                    r.x,
                    r.y,
                    r.width,
                    r.height,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinstance,
                    ptr::null(),
                )
            };
            if hwnd.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                destroy_hwnds(
                    created_windows
                        .into_iter()
                        .map(|w: MonitorOverlayWindow| w.hwnd),
                );
                return Err(PlatformError::Capture(
                    "CreateWindowExW failed for overlay window".to_string(),
                ));
            }
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
            }

            created_windows.push(MonitorOverlayWindow {
                hwnd,
                scale: if info.scale > 0.0 { info.scale } else { 1.0 },
                pixmap,
                surface,
                dirty: true,
            });
        }

        // Determine which monitor currently holds the mouse cursor.
        let cursor_px = cursor_position_px();
        let active_idx = cursor_px
            .and_then(|pt| {
                monitor_infos
                    .iter()
                    .position(|m| m.bounds_px.contains_point(pt))
            })
            .unwrap_or(0);

        let hwnds: Vec<HWND> = created_windows.iter().map(|w| w.hwnd).collect();
        let active_hwnd = hwnds[active_idx];

        {
            let mut inner = session.borrow_mut();
            inner.windows = created_windows;
            if let Some(pt) = cursor_px {
                let info = monitor_infos[active_idx];
                let scale = if info.scale > 0.0 { info.scale } else { 1.0 };
                let local_dip = PointF::new(
                    (pt.x - info.bounds_px.x) as f32 / scale,
                    (pt.y - info.bounds_px.y) as f32 / scale,
                );
                let _ = inner.state.mouse_move(active_idx, local_dip);
                inner.current_cursor = inner.state.cursor_for(active_idx, local_dip);
            }
            inner.mark_all_dirty();
        }

        // Show all overlay windows topmost without flickering, then focus the active monitor.
        unsafe {
            for &hwnd in &hwnds {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            ShowWindow(active_hwnd, SW_SHOW);
            SetForegroundWindow(active_hwnd);
            SetFocus(active_hwnd);
        }

        invalidate_all(&hwnds);

        Ok(Self {
            session,
            monitor_infos,
        })
    }

    pub fn monitor_info(&self, index: usize) -> Option<MonitorInfo> {
        self.monitor_infos.get(index).copied()
    }

    pub fn close(&mut self) {
        let (inline_edit, edit_color, hwnds) = {
            let mut inner = self.session.borrow_mut();
            inner.finished = true;
            inner.on_finish = None;
            let edit = inner.inline_edit.take();
            let edit_color = Rc::clone(&inner.edit_color);
            let hwnds: Vec<HWND> = inner.windows.drain(..).map(|w| w.hwnd).collect();
            (edit, edit_color, hwnds)
        };
        if let Some(edit) = inline_edit {
            edit.destroy();
        }
        edit_color.set(None);
        destroy_hwnds(hwnds.into_iter());
    }
}

impl Drop for OverlayHost {
    fn drop(&mut self) {
        self.close();
    }
}

impl OverlaySessionInner {
    fn mark_all_dirty(&mut self) {
        for win in &mut self.windows {
            win.dirty = true;
        }
    }

    fn all_hwnds(&self) -> Vec<HWND> {
        self.windows.iter().map(|w| w.hwnd).collect()
    }

    fn sync_edit_text_to_canvas(&mut self) {
        if let Some(edit) = &self.inline_edit {
            let text = edit.read_text();
            if let Some(canvas) = self.state.canvas_mut() {
                canvas.update_editing_text(text);
            }
        }
    }
}

/// Synchronizes the native Win32 inline `EDIT` control strictly OUTSIDE any `RefCell` borrow so
/// synchronous `WM_CTLCOLOREDIT` / `WM_SETFOCUS` messages never encounter borrow contention.
fn sync_inline_editor(session: &Rc<RefCell<OverlaySessionInner>>) {
    let (mut existing, edit_color, desired) = {
        let mut inner = session.borrow_mut();
        let existing = inner.inline_edit.take();
        let edit_color = Rc::clone(&inner.edit_color);
        if inner.finished {
            (existing, edit_color, None)
        } else {
            let desired = inner.state.active_monitor().and_then(|mon_idx| {
                let sel = inner.state.selection()?;
                let canvas = inner.state.canvas()?;
                let edit = canvas.editing_text()?.clone();
                let rect_logical = canvas
                    .editing_text_rect(&inner.text_rasterizer)
                    .unwrap_or_else(|| {
                        let lh = inner
                            .text_rasterizer
                            .default_line_height(TEXT_SIZES[edit.size.index()]);
                        RectF::new(edit.origin.x, edit.origin.y, 120.0, lh)
                    });
                let win = inner.windows.get(mon_idx)?;
                let origin_offset_px = PointF::new(sel.x * win.scale, sel.y * win.scale);
                Some((win.hwnd, win.scale, edit, rect_logical, origin_offset_px))
            });
            (existing, edit_color, desired)
        }
    };

    let updated = match desired {
        Some((parent_hwnd, scale, edit, rect_logical, origin_offset_px)) => {
            edit_color.set(Some(edit.color));
            let needs_recreate = existing
                .as_ref()
                .is_none_or(|e| e.parent_hwnd() != parent_hwnd);
            if needs_recreate {
                if let Some(old) = existing.take() {
                    old.destroy();
                }
                InlineTextEditor::create(parent_hwnd, &edit, rect_logical, origin_offset_px, scale)
            } else if let Some(mut editor) = existing.take() {
                editor.sync(&edit, rect_logical, origin_offset_px, scale, false);
                Some(editor)
            } else {
                None
            }
        }
        None => {
            if let Some(old) = existing.take() {
                old.destroy();
            }
            edit_color.set(None);
            None
        }
    };

    let discard = {
        let mut inner = session.borrow_mut();
        if inner.finished {
            updated
        } else {
            inner.inline_edit = updated;
            None
        }
    };
    if let Some(old) = discard {
        old.destroy();
        edit_color.set(None);
    }
}

fn register_overlay_class() -> Result<(), PlatformError> {
    let mut failed = false;
    REGISTER_OVERLAY_CLASS.call_once(|| {
        let class_name = to_wide_null(OVERLAY_CLASS_NAME);
        unsafe {
            let hinstance = GetModuleHandleW(ptr::null());
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(overlay_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: ptr::null_mut(),
                hCursor: LoadCursorW(ptr::null_mut(), IDC_CROSS),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            if RegisterClassExW(&wc) == 0 {
                failed = true;
            }
        }
    });
    if failed {
        Err(PlatformError::Capture(
            "RegisterClassExW failed for overlay class".to_string(),
        ))
    } else {
        Ok(())
    }
}

fn destroy_hwnds<I: Iterator<Item = HWND>>(hwnds: I) {
    unsafe {
        for hwnd in hwnds {
            if !hwnd.is_null() {
                DestroyWindow(hwnd);
            }
        }
    }
}

fn invalidate_all(hwnds: &[HWND]) {
    unsafe {
        for &hwnd in hwnds {
            if !hwnd.is_null() {
                InvalidateRect(hwnd, ptr::null(), 0);
            }
        }
    }
}

fn cursor_handle(cursor: OverlayCursor) -> windows_sys::Win32::UI::WindowsAndMessaging::HCURSOR {
    let id = match cursor {
        OverlayCursor::Crosshair => IDC_CROSS,
        OverlayCursor::Arrow => IDC_ARROW,
        OverlayCursor::OpenHand => IDC_HAND,
        OverlayCursor::ClosedHand => IDC_SIZEALL,
        OverlayCursor::IBeam => IDC_IBEAM,
    };
    unsafe { LoadCursorW(ptr::null_mut(), id) }
}

fn decode_lparam_point(lparam: LPARAM) -> (i32, i32) {
    let x = ((lparam & 0xFFFF) as u16 as i16) as i32;
    let y = (((lparam >> 16) & 0xFFFF) as u16 as i16) as i32;
    (x, y)
}

fn execute_command(session: &Rc<RefCell<OverlaySessionInner>>, cmd: OverlayCommand) {
    match cmd {
        OverlayCommand::None => {}
        OverlayCommand::Redraw => {
            sync_inline_editor(session);
            let hwnds = {
                let mut inner = session.borrow_mut();
                if inner.finished {
                    return;
                }
                inner.mark_all_dirty();
                inner.all_hwnds()
            };
            invalidate_all(&hwnds);
        }
        OverlayCommand::CopyHex(hex) => {
            let _ = copy_text(&hex);
        }
        OverlayCommand::Beep => unsafe {
            MessageBeep(MB_OK);
        },
        OverlayCommand::Finished(outcome) => {
            // Release the RefCell borrow completely BEFORE destroying windows or invoking callbacks.
            let (inline_edit, edit_color, hwnds, on_finish) = {
                let mut inner = session.borrow_mut();
                if inner.finished {
                    return;
                }
                inner.finished = true;
                if inner.left_down {
                    inner.left_down = false;
                    unsafe {
                        ReleaseCapture();
                    }
                }
                let edit = inner.inline_edit.take();
                let edit_color = Rc::clone(&inner.edit_color);
                let hwnds: Vec<HWND> = inner.windows.drain(..).map(|w| w.hwnd).collect();
                let cb = inner.on_finish.take();
                (edit, edit_color, hwnds, cb)
            };
            if let Some(edit) = inline_edit {
                edit.destroy();
            }
            edit_color.set(None);
            destroy_hwnds(hwnds.into_iter());
            if let Some(cb) = on_finish {
                cb(outcome);
            }
        }
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;
    if ctx_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(ctx_ptr));
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let monitor_index = (*ctx_ptr).monitor_index;
    let session = Rc::clone(&(*ctx_ptr).session);
    let edit_color = Rc::clone(&(*ctx_ptr).edit_color);

    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                if let Ok(mut inner) = session.try_borrow_mut() {
                    if !inner.finished && monitor_index < inner.windows.len() {
                        let OverlaySessionInner {
                            state,
                            text_rasterizer,
                            windows,
                            ..
                        } = &mut *inner;
                        let win = &mut windows[monitor_index];
                        if win.dirty {
                            Renderer::render_overlay_monitor(
                                &mut win.pixmap,
                                state,
                                monitor_index,
                                text_rasterizer,
                            );
                            win.surface.copy_from_pixmap(&win.pixmap);
                            win.dirty = false;
                        }
                        win.surface.blit_to(hdc, 0, 0);
                    }
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                let cursor = session
                    .try_borrow()
                    .map(|inner| inner.current_cursor)
                    .unwrap_or(OverlayCursor::Crosshair);
                SetCursor(cursor_handle(cursor));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let (should_focus, cmd, cursor) = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                let should_focus =
                    matches!(inner.state.phase(), OverlayPhase::Idle) && !inner.left_down;
                let cmd = if inner.left_down {
                    let shift = (wparam & MK_SHIFT_FLAG) != 0
                        || (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                    inner.state.mouse_drag(monitor_index, local_pt, shift)
                } else {
                    inner.state.mouse_move(monitor_index, local_pt)
                };
                let cursor = inner.state.cursor_for(monitor_index, local_pt);
                inner.current_cursor = cursor;
                (should_focus, cmd, cursor)
            };
            if should_focus {
                SetFocus(hwnd);
            }
            SetCursor(cursor_handle(cursor));
            execute_command(&session, cmd);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let click_count = if msg == WM_LBUTTONDBLCLK { 2 } else { 1 };
            let (x_px, y_px) = decode_lparam_point(lparam);
            SetFocus(hwnd);
            if click_count == 1 {
                SetCapture(hwnd);
            }
            let (cmd, cursor) = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                inner.sync_edit_text_to_canvas();
                if click_count == 1 {
                    inner.left_down = true;
                }
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                let OverlaySessionInner {
                    state,
                    text_rasterizer,
                    ..
                } = &mut *inner;
                let cmd = state.mouse_down(monitor_index, local_pt, click_count, text_rasterizer);
                let cursor = state.cursor_for(monitor_index, local_pt);
                inner.current_cursor = cursor;
                (cmd, cursor)
            };
            SetCursor(cursor_handle(cursor));
            execute_command(&session, cmd);
            // Always synchronize inline text editor after click (strictly outside RefCell borrow).
            sync_inline_editor(&session);
            0
        }
        WM_LBUTTONUP => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let was_down = {
                let mut inner = session.borrow_mut();
                let prev = inner.left_down;
                inner.left_down = false;
                prev
            };
            if was_down {
                ReleaseCapture();
            }
            let (cmd, cursor) = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                let cmd = inner.state.mouse_up(monitor_index, local_pt);
                let cursor = inner.state.cursor_for(monitor_index, local_pt);
                inner.current_cursor = cursor;
                (cmd, cursor)
            };
            SetCursor(cursor_handle(cursor));
            execute_command(&session, cmd);
            0
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut inner) = session.try_borrow_mut() {
                inner.left_down = false;
            }
            0
        }
        WM_RBUTTONDOWN => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let cmd = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                inner.sync_edit_text_to_canvas();
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                inner.state.right_click(monitor_index, local_pt)
            };
            execute_command(&session, cmd);
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u32;
            let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
            let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;

            // Translate Windows Ctrl+Y into Redo (Ctrl+Shift+Z) for native Windows ergonomics.
            let mapped = if ctrl && !shift && vk == 0x59 {
                Some((OverlayKey::Char('z'), true, true))
            } else {
                vk_to_overlay_key(vk).map(|k| (k, ctrl, shift))
            };

            if let Some((key, k_ctrl, k_shift)) = mapped {
                let cmd = {
                    let mut inner = session.borrow_mut();
                    if inner.finished || inner.state.is_editing_text() {
                        return 0;
                    }
                    let OverlaySessionInner {
                        state,
                        text_rasterizer,
                        ..
                    } = &mut *inner;
                    state.key_down(key, k_ctrl, k_shift, text_rasterizer)
                };
                execute_command(&session, cmd);
            }
            0
        }
        WM_COMMAND => {
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            let ctrl_hwnd = lparam as HWND;
            if code == EN_CHANGE {
                let matched = {
                    let mut inner = session.borrow_mut();
                    if inner.finished {
                        false
                    } else {
                        let matches_edit = inner
                            .inline_edit
                            .as_ref()
                            .is_some_and(|e| e.hwnd() == ctrl_hwnd && !e.is_suppressing_change());
                        if matches_edit {
                            inner.sync_edit_text_to_canvas();
                        }
                        matches_edit
                    }
                };
                if matched {
                    sync_inline_editor(&session);
                    let hwnds = {
                        let mut inner = session.borrow_mut();
                        if inner.finished {
                            Vec::new()
                        } else {
                            inner.mark_all_dirty();
                            inner.all_hwnds()
                        }
                    };
                    invalidate_all(&hwnds);
                }
            }
            0
        }
        WM_CTLCOLOREDIT => {
            // Read active color from lock-free/borrow-free Cell so synchronous WM_CTLCOLOREDIT
            // during CreateWindowExW / MoveWindow / WM_SETFONT never paints an opaque white box.
            if let Some(color) = edit_color.get() {
                return apply_ctlcolor(wparam as HDC, color);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_INLINE_EDIT_COMMIT => {
            let should_sync = {
                let mut inner = session.borrow_mut();
                if inner.finished {
                    false
                } else {
                    inner.sync_edit_text_to_canvas();
                    if let Some(canvas) = inner.state.canvas_mut() {
                        let _ = canvas.commit_text();
                    }
                    true
                }
            };
            if should_sync {
                sync_inline_editor(&session);
                let hwnds = {
                    let mut inner = session.borrow_mut();
                    if inner.finished {
                        Vec::new()
                    } else {
                        inner.mark_all_dirty();
                        inner.all_hwnds()
                    }
                };
                invalidate_all(&hwnds);
            }
            0
        }
        WM_INLINE_EDIT_REPAINT_BG => {
            if let Ok(mut inner) = session.try_borrow_mut() {
                if !inner.finished {
                    if monitor_index < inner.windows.len() {
                        inner.windows[monitor_index].dirty = true;
                    }
                    if let Some(edit) = &inner.inline_edit {
                        edit.invalidate_backdrop();
                    }
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
