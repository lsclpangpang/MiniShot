//! Fullscreen borderless topmost per-monitor overlay windows hosting `OverlayState`,
//! pre-baked dual-background dirty-rect DIB rendering, keyboard/mouse input, and native Win32
//! multiline `EDIT` box for IME text input.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;
use std::sync::Once;

use minishot_canvas::{
    AnnotationColor, MonitorInfo, OverlayCommand, OverlayCursor, OverlayKey, OverlayMode,
    OverlayOutcome, OverlayPhase, OverlayState, Renderer, TextRasterizer, TEXT_SIZES,
};
use minishot_core::{PointF, PointI, RectF, RectI};
use minishot_win_platform::capture::freeze_all_monitors;
use minishot_win_platform::clipboard::copy_text;
use minishot_win_platform::dpi::cursor_position_px;
use minishot_win_platform::text_gdi::GdiTextRasterizer;
use minishot_win_platform::windows_enum::visible_windows_excluding_self;
use minishot_win_platform::{to_wide_null, PlatformError};
use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL,
    VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, GetMessageTime,
    GetWindowLongPtrW, LoadCursorW, RegisterClassExW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_DBLCLKS, EN_CHANGE, GWLP_USERDATA, HCURSOR,
    HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, MB_OK,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOW, WM_CAPTURECHANGED, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOPMOST, WS_POPUP,
};

const MK_SHIFT_FLAG: usize = 0x0004;

#[link(name = "user32")]
extern "system" {
    fn MessageBeep(u_type: u32) -> i32;
}

use crate::common::{vk_to_overlay_key, DoubleClickDetector};
use crate::dib::DibSurface;
use crate::inline_edit::{
    apply_ctlcolor, InlineTextEditor, WM_INLINE_EDIT_COMMIT, WM_INLINE_EDIT_REPAINT_BG,
};

const OVERLAY_CLASS_NAME: &str = "MiniShotOverlayWindow";
static REGISTER_OVERLAY_CLASS: Once = Once::new();

/// Cached shared system `HCURSOR` handles loaded once per overlay session (shared cursors must
/// not be destroyed).
struct CursorCache {
    crosshair: HCURSOR,
    arrow: HCURSOR,
    open_hand: HCURSOR,
    closed_hand: HCURSOR,
    ibeam: HCURSOR,
}

impl CursorCache {
    fn load() -> Self {
        unsafe {
            Self {
                crosshair: LoadCursorW(ptr::null_mut(), IDC_CROSS),
                arrow: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                open_hand: LoadCursorW(ptr::null_mut(), IDC_HAND),
                closed_hand: LoadCursorW(ptr::null_mut(), IDC_SIZEALL),
                ibeam: LoadCursorW(ptr::null_mut(), IDC_IBEAM),
            }
        }
    }

    const fn get(&self, cursor: OverlayCursor) -> HCURSOR {
        match cursor {
            OverlayCursor::Crosshair => self.crosshair,
            OverlayCursor::Arrow => self.arrow,
            OverlayCursor::OpenHand => self.open_hand,
            OverlayCursor::ClosedHand => self.closed_hand,
            OverlayCursor::IBeam => self.ibeam,
        }
    }
}

struct MonitorOverlayWindow {
    hwnd: HWND,
    scale: f32,
    bounds_px: RectI,
    bright_bg: Pixmap,
    dimmed_bg: Pixmap,
    pixmap: Pixmap,
    surface: DibSurface,
    /// Accumulated dirty pixel rect waiting for the next `WM_PAINT`.
    pending_dirty: Option<RectI>,
    /// Dynamic bounds from the last frame actually painted into `pixmap`/`surface`.
    /// Updated ONLY inside `WM_PAINT` so coalesced `WM_MOUSEMOVE` bursts never leave ghosts.
    rendered_dynamic_bounds: Option<RectI>,
    initialized: bool,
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
    drag_origin: Option<PointF>,
    dbl_click: DoubleClickDetector,
    current_cursor: OverlayCursor,
    cursors: CursorCache,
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
    ///
    /// `owner_hwnd` MUST be a hidden top-level `WS_OVERLAPPED` window (never `HWND_MESSAGE`).
    /// Passing it as the owner of `WS_POPUP` hides the overlay from the taskbar without needing
    /// `WS_EX_TOOLWINDOW`, allowing the fullscreen popup to reliably sit above `Shell_TrayWnd`.
    pub fn start(
        owner_hwnd: HWND,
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

        // Pre-bake `(bright_bg, dimmed_bg)` once per monitor before constructing windows so
        // every drag frame only copies the changed dirty sub-rectangle.
        let mut backgrounds = Vec::with_capacity(frozen_monitors.len());
        for frozen in &frozen_monitors {
            let Some(pair) = Renderer::build_overlay_backgrounds(&frozen.image) else {
                return Err(PlatformError::Capture(
                    "failed to build overlay background surfaces".to_string(),
                ));
            };
            backgrounds.push(pair);
        }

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
            drag_origin: None,
            dbl_click: DoubleClickDetector::new(),
            current_cursor: OverlayCursor::Crosshair,
            cursors: CursorCache::load(),
        }));

        let class_name = to_wide_null(OVERLAY_CLASS_NAME);
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

        let mut created_windows = Vec::with_capacity(monitor_infos.len());
        for (idx, (info, (bright_bg, dimmed_bg))) in
            monitor_infos.iter().zip(backgrounds).enumerate()
        {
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

            // Use `WS_EX_TOPMOST` (WITHOUT `WS_EX_TOOLWINDOW`) owned by the hidden top-level
            // controller window so the overlay is omitted from the taskbar AND wins z-order over
            // the Windows taskbar (`Shell_TrayWnd`).
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST,
                    class_name.as_ptr(),
                    ptr::null(),
                    WS_POPUP,
                    r.x,
                    r.y,
                    r.width,
                    r.height,
                    owner_hwnd,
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

            let local_bounds = RectI::new(0, 0, r.width, r.height);
            created_windows.push(MonitorOverlayWindow {
                hwnd,
                scale: if info.scale > 0.0 { info.scale } else { 1.0 },
                bounds_px: local_bounds,
                bright_bg,
                dimmed_bg,
                pixmap,
                surface,
                pending_dirty: Some(local_bounds),
                rendered_dynamic_bounds: None,
                initialized: false,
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

        let initial_targets = {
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
            inner.mark_full_dirty_all()
        };

        // Foreground the active fullscreen overlay first, then explicitly position every monitor's
        // overlay at `HWND_TOPMOST` with exact monitor bounds so `Shell_TrayWnd` yields z-order.
        unsafe {
            ShowWindow(active_hwnd, SW_SHOW);
            SetForegroundWindow(active_hwnd);
            BringWindowToTop(active_hwnd);
            SetFocus(active_hwnd);
            for (idx, &hwnd) in hwnds.iter().enumerate() {
                let r = monitor_infos[idx].bounds_px;
                let flags = if idx == active_idx {
                    SWP_SHOWWINDOW
                } else {
                    SWP_SHOWWINDOW | SWP_NOACTIVATE
                };
                SetWindowPos(hwnd, HWND_TOPMOST, r.x, r.y, r.width, r.height, flags);
            }
        }

        invalidate_rects(&initial_targets);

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
    fn mark_full_dirty_all(&mut self) -> Vec<(HWND, Option<RectI>)> {
        let mut targets = Vec::with_capacity(self.windows.len());
        for win in &mut self.windows {
            win.pending_dirty = Some(win.bounds_px);
            targets.push((win.hwnd, None));
        }
        targets
    }

    /// Computes minimal per-monitor dirty rectangles (`last_rendered_dynamic ∪ curr_dynamic`)
    /// without mutating `rendered_dynamic_bounds` (which only updates after `WM_PAINT` draws).
    fn collect_dirty_targets(&mut self) -> Vec<(HWND, Option<RectI>)> {
        let OverlaySessionInner {
            state,
            text_rasterizer,
            windows,
            ..
        } = self;
        let mut targets = Vec::new();
        for (idx, win) in windows.iter_mut().enumerate() {
            if !win.initialized {
                win.pending_dirty = Some(win.bounds_px);
                targets.push((win.hwnd, None));
                continue;
            }
            let curr_dyn = Renderer::compute_overlay_dynamic_bounds(state, idx, text_rasterizer);
            let combined = match (win.rendered_dynamic_bounds, curr_dyn) {
                (Some(prev), Some(curr)) => Some(prev.union(curr)),
                (Some(prev), None) => Some(prev),
                (None, Some(curr)) => Some(curr),
                (None, None) => None,
            };
            if let Some(rect) = combined.and_then(|r| r.intersect(win.bounds_px)) {
                win.pending_dirty = Some(match win.pending_dirty {
                    Some(existing) => existing.union(rect),
                    None => rect,
                });
                targets.push((win.hwnd, Some(rect)));
            }
        }
        targets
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

fn invalidate_rects(targets: &[(HWND, Option<RectI>)]) {
    unsafe {
        for &(hwnd, rect) in targets {
            if hwnd.is_null() {
                continue;
            }
            if let Some(r) = rect {
                if !r.is_empty() {
                    let wr = RECT {
                        left: r.x,
                        top: r.y,
                        right: r.right(),
                        bottom: r.bottom(),
                    };
                    InvalidateRect(hwnd, &wr, 0);
                }
            } else {
                InvalidateRect(hwnd, ptr::null(), 0);
            }
        }
    }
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
            let needs_inline_sync = {
                let inner = session.borrow();
                if inner.finished {
                    return;
                }
                inner.state.is_editing_text() || inner.inline_edit.is_some()
            };
            if needs_inline_sync {
                sync_inline_editor(session);
            }
            let targets = {
                let mut inner = session.borrow_mut();
                if inner.finished {
                    return;
                }
                inner.collect_dirty_targets()
            };
            invalidate_rects(&targets);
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
                        if let Some(dirty) = win.pending_dirty.take() {
                            let actual = Renderer::render_overlay_monitor_dirty(
                                &mut win.pixmap,
                                &win.bright_bg,
                                &win.dimmed_bg,
                                dirty,
                                state,
                                monitor_index,
                                text_rasterizer,
                            );
                            if !actual.is_empty() {
                                win.surface.copy_rect_from_pixmap(&win.pixmap, actual);
                            }
                            win.rendered_dynamic_bounds = Renderer::compute_overlay_dynamic_bounds(
                                state,
                                monitor_index,
                                text_rasterizer,
                            );
                            win.initialized = true;
                        }
                        let paint_rect = RectI::from_ltrb(
                            ps.rcPaint.left,
                            ps.rcPaint.top,
                            ps.rcPaint.right,
                            ps.rcPaint.bottom,
                        );
                        if let Some(vis) = paint_rect.intersect(win.bounds_px) {
                            win.surface
                                .blit_subrect_to(hdc, PointI::new(vis.x, vis.y), vis);
                        }
                    }
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                let hcursor = session
                    .try_borrow()
                    .map(|inner| inner.cursors.get(inner.current_cursor))
                    .unwrap_or(ptr::null_mut());
                if !hcursor.is_null() {
                    SetCursor(hcursor);
                }
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let (should_focus, cmd, new_hcursor) = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                let should_focus =
                    matches!(inner.state.phase(), OverlayPhase::Idle) && !inner.left_down;
                let cmd = if inner.left_down {
                    if let Some(origin) = inner.drag_origin {
                        if origin.distance_to(local_pt) >= 4.0 {
                            inner.dbl_click.cancel();
                        }
                    }
                    let shift = (wparam & MK_SHIFT_FLAG) != 0
                        || (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                    inner.state.mouse_drag(monitor_index, local_pt, shift)
                } else {
                    inner.state.mouse_move(monitor_index, local_pt)
                };
                let cursor = inner.state.cursor_for(monitor_index, local_pt);
                let new_hcursor = if cursor != inner.current_cursor {
                    inner.current_cursor = cursor;
                    Some(inner.cursors.get(cursor))
                } else {
                    None
                };
                (should_focus, cmd, new_hcursor)
            };
            if should_focus && GetFocus() != hwnd {
                SetFocus(hwnd);
            }
            if let Some(hcursor) = new_hcursor {
                SetCursor(hcursor);
            }
            execute_command(&session, cmd);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            if GetFocus() != hwnd {
                SetFocus(hwnd);
            }
            let (cmd, hcursor, should_capture) = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                inner.sync_edit_text_to_canvas();
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                let on_toolbar = inner.state.active_monitor() == Some(monitor_index)
                    && inner
                        .state
                        .toolbar_layout()
                        .is_some_and(|l| l.bounds().contains(local_pt));
                let was_editing_text = inner.state.is_editing_text();
                let click_count = if on_toolbar || was_editing_text {
                    inner.dbl_click.cancel();
                    if msg == WM_LBUTTONDBLCLK {
                        2
                    } else {
                        1
                    }
                } else {
                    inner.dbl_click.on_button_down(
                        msg == WM_LBUTTONDBLCLK,
                        GetMessageTime() as u32,
                        GetDoubleClickTime(),
                        monitor_index,
                        local_pt,
                    )
                };
                let OverlaySessionInner {
                    state,
                    text_rasterizer,
                    ..
                } = &mut *inner;
                let cmd = state.mouse_down(monitor_index, local_pt, click_count, text_rasterizer);
                let should_capture =
                    !matches!(cmd, OverlayCommand::Finished(_)) && !state.is_editing_text();
                if should_capture {
                    inner.left_down = true;
                    inner.drag_origin = Some(local_pt);
                } else {
                    inner.left_down = false;
                    inner.drag_origin = None;
                }
                let cursor = inner.state.cursor_for(monitor_index, local_pt);
                inner.current_cursor = cursor;
                (cmd, inner.cursors.get(cursor), should_capture)
            };
            if should_capture {
                SetCapture(hwnd);
            }
            SetCursor(hcursor);
            execute_command(&session, cmd);
            // Synchronize inline text editor after click (strictly outside RefCell borrow).
            let needs_sync = session.try_borrow().is_ok_and(|s| {
                !s.finished && (s.state.is_editing_text() || s.inline_edit.is_some())
            });
            if needs_sync {
                sync_inline_editor(&session);
            }
            0
        }
        WM_LBUTTONUP => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let was_down = {
                let mut inner = session.borrow_mut();
                let prev = inner.left_down;
                inner.left_down = false;
                inner.drag_origin = None;
                prev
            };
            if was_down {
                ReleaseCapture();
            }
            let (cmd, hcursor) = {
                let mut inner = session.borrow_mut();
                if inner.finished || monitor_index >= inner.windows.len() {
                    return 0;
                }
                let scale = inner.windows[monitor_index].scale;
                let local_pt = PointF::new(x_px as f32 / scale, y_px as f32 / scale);
                let cmd = inner.state.mouse_up(monitor_index, local_pt);
                let cursor = inner.state.cursor_for(monitor_index, local_pt);
                inner.current_cursor = cursor;
                (cmd, inner.cursors.get(cursor))
            };
            SetCursor(hcursor);
            execute_command(&session, cmd);
            0
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut inner) = session.try_borrow_mut() {
                inner.left_down = false;
                inner.drag_origin = None;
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
                inner.dbl_click.cancel();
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
                    inner.dbl_click.cancel();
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
                    let targets = {
                        let mut inner = session.borrow_mut();
                        if inner.finished {
                            Vec::new()
                        } else {
                            inner.collect_dirty_targets()
                        }
                    };
                    invalidate_rects(&targets);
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
                let targets = {
                    let mut inner = session.borrow_mut();
                    if inner.finished {
                        Vec::new()
                    } else {
                        inner.collect_dirty_targets()
                    }
                };
                invalidate_rects(&targets);
            }
            0
        }
        WM_INLINE_EDIT_REPAINT_BG => {
            if let Ok(mut inner) = session.try_borrow_mut() {
                if !inner.finished {
                    let OverlaySessionInner {
                        state,
                        text_rasterizer,
                        windows,
                        inline_edit,
                        ..
                    } = &mut *inner;
                    if let Some(win) = windows.get_mut(monitor_index) {
                        let curr = Renderer::compute_overlay_dynamic_bounds(
                            state,
                            monitor_index,
                            text_rasterizer,
                        );
                        let dirty = match (win.rendered_dynamic_bounds, curr) {
                            (Some(a), Some(b)) => a.union(b),
                            (Some(a), None) => a,
                            (None, Some(b)) => b,
                            (None, None) => win.bounds_px,
                        };
                        win.pending_dirty = Some(match win.pending_dirty {
                            Some(existing) => existing.union(dirty),
                            None => dirty,
                        });
                    }
                    if let Some(edit) = inline_edit {
                        edit.invalidate_backdrop();
                    }
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
