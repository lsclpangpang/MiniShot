//! Scrollable standalone editor window for stitched long screenshots, sharing `CanvasState`,
//! `ToolbarModel`, `Renderer`, `DibSurface`, and native Win32 multiline `EDIT` IME text input
//! with the fullscreen overlay.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;
use std::sync::Once;

use minishot_canvas::{
    AnnotationColor, CanvasContent, CanvasState, Renderer, TextRasterizer, Tool, ToolbarAction,
    ToolbarEvent, ToolbarLayout, ToolbarModel, ToolbarVariant, TEXT_SIZES,
};
use minishot_core::{ExportAction, PointF, RectF, RgbaImage, SizeF};
use minishot_win_platform::dpi::{cursor_position_px, enumerate_monitors, monitor_scale_for_hwnd};
use minishot_win_platform::text_gdi::GdiTextRasterizer;
use minishot_win_platform::to_wide_null;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::SetScrollInfo;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetMessageTime, GetScrollInfo,
    GetWindowLongPtrW, LoadCursorW, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_DBLCLKS, EN_CHANGE, GWLP_USERDATA, HTCLIENT,
    IDC_ARROW, IDC_CROSS, IDC_IBEAM, MINMAXINFO, SB_BOTTOM, SB_HORZ, SB_LINEDOWN, SB_LINELEFT,
    SB_LINERIGHT, SB_LINEUP, SB_PAGEDOWN, SB_PAGELEFT, SB_PAGERIGHT, SB_PAGEUP, SB_THUMBPOSITION,
    SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLINFO, SIF_PAGE, SIF_POS, SIF_RANGE, SIF_TRACKPOS,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WM_CAPTURECHANGED, WM_CLOSE, WM_COMMAND,
    WM_CTLCOLOREDIT, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_HSCROLL, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_VSCROLL, WNDCLASSEXW, WS_HSCROLL,
    WS_OVERLAPPEDWINDOW, WS_VSCROLL,
};

const MK_SHIFT_FLAG: usize = 0x0004;

use crate::common::{
    clamp_scroll_offset, compute_editor_initial_client_dip, compute_editor_viewport_and_scroll,
    dip_to_px, DoubleClickDetector,
};
use crate::dib::DibSurface;
use crate::inline_edit::{
    apply_ctlcolor, InlineTextEditor, WM_INLINE_EDIT_COMMIT, WM_INLINE_EDIT_REPAINT_BG,
};
use crate::tray::load_window_icon;

const EDITOR_CLASS_NAME: &str = "MiniShotEditorWindow";
static REGISTER_EDITOR_CLASS: Once = Once::new();

const MIN_CLIENT_W_DIP: f32 = 480.0;
const MIN_CLIENT_H_DIP: f32 = 300.0;
const TOOLBAR_MARGIN_DIP: f32 = 8.0;

struct EditorInner {
    hwnd: HWND,
    canvas: CanvasState,
    toolbar_model: ToolbarModel,
    toolbar_layout: ToolbarLayout,
    text_rasterizer: GdiTextRasterizer,
    window_scale: f32,
    client_w_px: i32,
    client_h_px: i32,
    scroll_x_px: i32,
    scroll_y_px: i32,
    updating_scrollbars: bool,
    pixmap: Option<Pixmap>,
    surface: Option<DibSurface>,
    dirty: bool,
    closing: bool,
    dragging_canvas: bool,
    drag_origin: Option<PointF>,
    dbl_click: DoubleClickDetector,
    inline_edit: Option<InlineTextEditor>,
    edit_color: Rc<Cell<Option<AnnotationColor>>>,
    on_export: Box<dyn Fn(RgbaImage, f32, ExportAction)>,
    on_close: Option<Box<dyn FnOnce(HWND)>>,
}

struct EditorContext {
    inner: Rc<RefCell<EditorInner>>,
    edit_color: Rc<Cell<Option<AnnotationColor>>>,
}

pub struct EditorWindowHost {
    hwnd: HWND,
}

impl EditorWindowHost {
    pub fn open(
        image: RgbaImage,
        scale: f32,
        on_export: Box<dyn Fn(RgbaImage, f32, ExportAction)>,
        on_close: Box<dyn FnOnce(HWND)>,
    ) -> Option<Self> {
        if !register_editor_class() {
            return None;
        }

        let content_scale = if scale > 0.0 { scale } else { 1.0 };
        let title = format!("长截图 {} × {}", image.width(), image.height());
        let canvas = CanvasState::new(CanvasContent::new(image, content_scale));
        let toolbar_model = ToolbarModel::new(ToolbarVariant::Editor {
            long_capture: false,
        });
        let toolbar_layout = ToolbarLayout::compute(&toolbar_model);

        // Choose the monitor under cursor (fallback to first monitor or 1920x1040 @ 1.0).
        // Because `EditorInner::render_frame` blits the image at 1:1 physical pixels, convert the
        // image's physical dimensions into DIPs using the target monitor's `initial_scale` so
        // mixed-DPI captures open at an accurate initial client size.
        let (work_px, initial_scale) = pick_initial_monitor_work_area(content_scale);
        let work_dip = SizeF::new(
            work_px.width as f32 / initial_scale,
            work_px.height as f32 / initial_scale,
        );
        let img_phys = canvas.content().image();
        let image_dip_for_monitor = SizeF::new(
            img_phys.width() as f32 / initial_scale,
            img_phys.height() as f32 / initial_scale,
        );
        let client_dip =
            compute_editor_initial_client_dip(image_dip_for_monitor, toolbar_layout.size, work_dip);
        let client_w_px = dip_to_px(client_dip.width, initial_scale, 480);
        let client_h_px = dip_to_px(client_dip.height, initial_scale, 300);

        let style = WS_OVERLAPPEDWINDOW | WS_VSCROLL | WS_HSCROLL;
        let dpi = (initial_scale * 96.0).round().max(96.0) as u32;
        let mut adj = RECT {
            left: 0,
            top: 0,
            right: client_w_px,
            bottom: client_h_px,
        };
        unsafe {
            AdjustWindowRectExForDpi(&mut adj, style, 0, 0, dpi);
        }
        let outer_w = (adj.right - adj.left).min(work_px.width);
        let outer_h = (adj.bottom - adj.top).min(work_px.height);
        let pos_x = work_px.x + ((work_px.width - outer_w) / 2).max(0);
        let pos_y = work_px.y + ((work_px.height - outer_h) / 2).max(0);

        let class_name = to_wide_null(EDITOR_CLASS_NAME);
        let title_w = to_wide_null(&title);
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title_w.as_ptr(),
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

        let actual_scale = monitor_scale_for_hwnd(hwnd);
        let window_scale = if actual_scale > 0.0 {
            actual_scale
        } else {
            initial_scale
        };

        let mut cr: RECT = unsafe { std::mem::zeroed() };
        unsafe {
            GetClientRect(hwnd, &mut cr);
        }
        let cw = (cr.right - cr.left).max(1);
        let ch = (cr.bottom - cr.top).max(1);

        let edit_color = Rc::new(Cell::new(None));
        let inner = Rc::new(RefCell::new(EditorInner {
            hwnd,
            canvas,
            toolbar_model,
            toolbar_layout,
            text_rasterizer: GdiTextRasterizer,
            window_scale,
            client_w_px: cw,
            client_h_px: ch,
            scroll_x_px: 0,
            scroll_y_px: 0,
            updating_scrollbars: false,
            pixmap: None,
            surface: None,
            dirty: true,
            closing: false,
            dragging_canvas: false,
            drag_origin: None,
            dbl_click: DoubleClickDetector::new(),
            inline_edit: None,
            edit_color: Rc::clone(&edit_color),
            on_export,
            on_close: Some(on_close),
        }));

        {
            let mut st = inner.borrow_mut();
            st.recompute_toolbar_layout();
        }

        let ctx_ptr = Box::into_raw(Box::new(EditorContext {
            inner: Rc::clone(&inner),
            edit_color,
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
        }
        // Apply scrollbars strictly outside any RefCell borrow so synchronous WM_SIZE is safe.
        apply_scrollbars(&inner);
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            InvalidateRect(hwnd, ptr::null(), 0);
        }

        Some(Self { hwnd })
    }

    pub const fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn close(&mut self) {
        if !self.hwnd.is_null() {
            let h = self.hwnd;
            self.hwnd = ptr::null_mut();
            unsafe {
                DestroyWindow(h);
            }
        }
    }
}

fn pick_initial_monitor_work_area(fallback_scale: f32) -> (minishot_core::RectI, f32) {
    if let Ok(monitors) = enumerate_monitors() {
        if !monitors.is_empty() {
            let cursor = cursor_position_px();
            let chosen = cursor
                .and_then(|pt| monitors.iter().find(|m| m.bounds_px.contains_point(pt)))
                .unwrap_or(&monitors[0]);
            let s = if chosen.scale > 0.0 {
                chosen.scale
            } else {
                fallback_scale
            };
            return (chosen.work_area_px, s);
        }
    }
    (minishot_core::RectI::new(0, 0, 1920, 1040), fallback_scale)
}

impl EditorInner {
    fn toolbar_bar_height_px(&self) -> i32 {
        dip_to_px(
            self.toolbar_layout.size.height + TOOLBAR_MARGIN_DIP * 2.0,
            self.window_scale,
            40,
        )
    }

    fn viewport_height_px(&self) -> i32 {
        (self.client_h_px - self.toolbar_bar_height_px()).max(1)
    }

    fn content_size_px(&self) -> (i32, i32) {
        let img = self.canvas.content().image();
        (img.width() as i32, img.height() as i32)
    }

    fn content_origin_px(&self) -> (i32, i32) {
        let (img_w, _) = self.content_size_px();
        let x = if img_w < self.client_w_px {
            (self.client_w_px - img_w) / 2
        } else {
            -self.scroll_x_px
        };
        let y = self.toolbar_bar_height_px() - self.scroll_y_px;
        (x, y)
    }

    fn recompute_toolbar_layout(&mut self) {
        let mut layout = ToolbarLayout::compute(&self.toolbar_model);
        let client_w_dip = self.client_w_px as f32 / self.window_scale;
        let x = ((client_w_dip - layout.size.width) * 0.5).max(TOOLBAR_MARGIN_DIP);
        layout.origin = PointF::new(x.round(), TOOLBAR_MARGIN_DIP);
        self.toolbar_layout = layout;
    }

    fn clamp_scroll(&mut self) {
        let (img_w, img_h) = self.content_size_px();
        self.scroll_x_px = clamp_scroll_offset(self.scroll_x_px, img_w, self.client_w_px);
        let (_, clamped_y) = compute_editor_viewport_and_scroll(
            self.client_h_px,
            self.toolbar_bar_height_px(),
            img_h,
            self.scroll_y_px,
        );
        self.scroll_y_px = clamped_y;
    }

    fn compute_scroll_infos(&mut self) -> (HWND, SCROLLINFO, SCROLLINFO) {
        self.clamp_scroll();
        let (img_w, img_h) = self.content_size_px();
        let vh = self.viewport_height_px();
        let vw = self.client_w_px.max(1);

        let v_info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: (img_h - 1).max(0),
            nPage: vh as u32,
            nPos: self.scroll_y_px,
            nTrackPos: 0,
        };
        let h_info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: (img_w - 1).max(0),
            nPage: vw as u32,
            nPos: self.scroll_x_px,
            nTrackPos: 0,
        };
        (self.hwnd, v_info, h_info)
    }

    fn client_px_to_canvas_dip(&self, x_px: i32, y_px: i32) -> PointF {
        let (ox, oy) = self.content_origin_px();
        let s = self.canvas.content().scale();
        PointF::new((x_px - ox) as f32 / s, (y_px - oy) as f32 / s)
    }

    fn sync_edit_text_to_canvas(&mut self) {
        if let Some(edit) = &self.inline_edit {
            let text = edit.read_text();
            self.canvas.update_editing_text(text);
        }
    }

    fn render_frame(&mut self) {
        let w = self.client_w_px.max(1) as u32;
        let h = self.client_h_px.max(1) as u32;

        let need_alloc = self
            .pixmap
            .as_ref()
            .is_none_or(|p| p.width() != w || p.height() != h);
        if need_alloc {
            self.pixmap = Pixmap::new(w, h);
            self.surface = DibSurface::new(w, h);
        }

        let (ox, oy) = self.content_origin_px();
        let bar_h = self.toolbar_bar_height_px();
        let editing_rect = self.canvas.editing_text_rect(&self.text_rasterizer);

        if let (Some(pixmap), Some(surface)) = (self.pixmap.as_mut(), self.surface.as_mut()) {
            // Subtle dark backdrop so light screenshots have clear visual edges.
            pixmap.fill(Color::from_rgba8(44, 44, 48, 255));

            Renderer::render_canvas_onto(
                pixmap,
                PointF::new(ox as f32, oy as f32),
                self.canvas.content(),
                self.canvas.annotations(),
                self.canvas.selected(),
                editing_rect,
                &self.text_rasterizer,
            );

            // Paint pinned top toolbar header background so scrolled content clips underneath.
            if let Some(header_rect) = Rect::from_xywh(0.0, 0.0, w as f32, bar_h as f32) {
                let mut pb = PathBuilder::new();
                pb.push_rect(header_rect);
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color_rgba8(32, 32, 36, 255);
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
            if let Some(divider_rect) =
                Rect::from_xywh(0.0, (bar_h - 1).max(0) as f32, w as f32, 1.0)
            {
                let mut pb = PathBuilder::new();
                pb.push_rect(divider_rect);
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.set_color_rgba8(62, 62, 68, 255);
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }

            Renderer::render_toolbar_with_history(
                pixmap,
                &self.toolbar_layout,
                &self.toolbar_model,
                self.window_scale,
                &self.text_rasterizer,
                self.canvas.can_undo(),
                self.canvas.can_redo(),
            );

            surface.copy_from_pixmap(pixmap);
        }

        self.dirty = false;
    }

    fn mark_dirty(&mut self) -> HWND {
        self.dirty = true;
        self.hwnd
    }
}

fn invalidate_hwnd(hwnd: HWND) {
    if !hwnd.is_null() {
        unsafe {
            InvalidateRect(hwnd, ptr::null(), 0);
        }
    }
}

/// Applies Win32 scrollbar ranges/pages/positions strictly OUTSIDE any `RefCell` borrow so
/// synchronous nested `WM_SIZE` dispatches (when a scrollbar appears or hides) never panic.
///
/// Captures `(orig_w, orig_h)` BEFORE `SetScrollInfo` because nested `WM_SIZE` updates
/// `st.client_w_px` / `st.client_h_px` synchronously during `SetScrollInfo`; comparing against
/// `(orig_w, orig_h)` guarantees Pass 1 always recomputes `SB_VERT.nPage` when `SB_HORZ` appears.
fn apply_scrollbars(inner_rc: &Rc<RefCell<EditorInner>>) {
    for pass in 0..2 {
        let (hwnd, v_info, h_info, orig_w, orig_h) = {
            let mut st = inner_rc.borrow_mut();
            if st.updating_scrollbars {
                return;
            }
            st.updating_scrollbars = true;
            let (orig_w, orig_h) = (st.client_w_px, st.client_h_px);
            let (hwnd, v_info, h_info) = st.compute_scroll_infos();
            (hwnd, v_info, h_info, orig_w, orig_h)
        };

        let mut cr: RECT = unsafe { std::mem::zeroed() };
        unsafe {
            SetScrollInfo(hwnd, SB_VERT, &v_info, 1);
            SetScrollInfo(hwnd, SB_HORZ, &h_info, 1);
            GetClientRect(hwnd, &mut cr);
        }

        let new_w = (cr.right - cr.left).max(1);
        let new_h = (cr.bottom - cr.top).max(1);
        let size_changed = {
            let mut st = inner_rc.borrow_mut();
            st.updating_scrollbars = false;
            let changed_from_orig = new_w != orig_w || new_h != orig_h;
            if new_w != st.client_w_px || new_h != st.client_h_px || changed_from_orig {
                st.client_w_px = new_w;
                st.client_h_px = new_h;
                st.recompute_toolbar_layout();
                st.clamp_scroll();
                st.dirty = true;
            }
            changed_from_orig
        };

        if !size_changed || pass == 1 {
            break;
        }
    }
}

/// Synchronizes the native Win32 inline `EDIT` control strictly OUTSIDE any `RefCell` borrow so
/// synchronous `WM_CTLCOLOREDIT` / `WM_SETFOCUS` never contend on `inner_rc`.
fn sync_inline_editor(inner_rc: &Rc<RefCell<EditorInner>>) {
    let (hwnd, mut existing, edit_color, desired) = {
        let mut st = inner_rc.borrow_mut();
        let existing = st.inline_edit.take();
        let edit_color = Rc::clone(&st.edit_color);
        let desired = st.canvas.editing_text().cloned().map(|edit| {
            let rect_logical = st
                .canvas
                .editing_text_rect(&st.text_rasterizer)
                .unwrap_or_else(|| {
                    let lh = st
                        .text_rasterizer
                        .default_line_height(TEXT_SIZES[edit.size.index()]);
                    RectF::new(edit.origin.x, edit.origin.y, 120.0, lh)
                });
            let (ox, oy) = st.content_origin_px();
            (
                edit,
                rect_logical,
                PointF::new(ox as f32, oy as f32),
                st.canvas.content().scale(),
            )
        });
        (st.hwnd, existing, edit_color, desired)
    };

    let updated = match desired {
        Some((edit, rect_logical, origin_offset_px, scale)) => {
            edit_color.set(Some(edit.color));
            if let Some(mut editor) = existing.take() {
                editor.sync(&edit, rect_logical, origin_offset_px, scale, false);
                Some(editor)
            } else {
                InlineTextEditor::create(hwnd, &edit, rect_logical, origin_offset_px, scale)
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

    inner_rc.borrow_mut().inline_edit = updated;
}

/// Commits any active inline text edit before scrolling so the child `EDIT` HWND can never
/// scroll on top of the pinned top toolbar.
fn commit_inline_text_if_active(inner_rc: &Rc<RefCell<EditorInner>>) -> bool {
    let was_editing = {
        let mut st = inner_rc.borrow_mut();
        if st.canvas.is_editing_text() {
            st.sync_edit_text_to_canvas();
            let _ = st.canvas.commit_text();
            st.dirty = true;
            true
        } else {
            false
        }
    };
    if was_editing {
        sync_inline_editor(inner_rc);
    }
    was_editing
}

fn export_and_close(inner_rc: &Rc<RefCell<EditorInner>>, action: ExportAction) {
    let (already_closing, edit_to_destroy, edit_color) = {
        let mut st = inner_rc.borrow_mut();
        if st.closing {
            (true, None, Rc::clone(&st.edit_color))
        } else {
            st.closing = true;
            st.sync_edit_text_to_canvas();
            (false, st.inline_edit.take(), Rc::clone(&st.edit_color))
        }
    };
    if already_closing {
        return;
    }
    if let Some(edit) = edit_to_destroy {
        edit.destroy();
    }
    edit_color.set(None);

    let payload = {
        let mut st = inner_rc.borrow_mut();
        let scale = st.canvas.content().scale();
        let hwnd = st.hwnd;
        let EditorInner {
            canvas,
            text_rasterizer,
            ..
        } = &mut *st;
        let img = canvas.render(text_rasterizer);
        (img, scale, hwnd)
    };

    if let (Some(img), scale, hwnd) = payload {
        // Invoke callback with borrow released cleanly (callback posts to controller).
        let st = inner_rc.borrow();
        (st.on_export)(img, scale, action);
        drop(st);
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

fn register_editor_class() -> bool {
    let mut ok = true;
    REGISTER_EDITOR_CLASS.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let cls = to_wide_null(EDITOR_CLASS_NAME);
        let icon = load_window_icon();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(editor_wnd_proc),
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

fn decode_lparam_point(lparam: LPARAM) -> (i32, i32) {
    let x = ((lparam & 0xFFFF) as u16 as i16) as i32;
    let y = (((lparam >> 16) & 0xFFFF) as u16 as i16) as i32;
    (x, y)
}

unsafe extern "system" fn editor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorContext;
    if ctx_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let ctx = Box::from_raw(ctx_ptr);
        let on_close = ctx.inner.borrow_mut().on_close.take();
        if let Some(cb) = on_close {
            cb(hwnd);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let inner_rc = Rc::clone(&(*ctx_ptr).inner);
    let edit_color = Rc::clone(&(*ctx_ptr).edit_color);

    match msg {
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            if let Ok(st) = inner_rc.try_borrow() {
                let mmi = &mut *(lparam as *mut MINMAXINFO);
                mmi.ptMinTrackSize.x = dip_to_px(MIN_CLIENT_W_DIP, st.window_scale, 480);
                mmi.ptMinTrackSize.y = dip_to_px(MIN_CLIENT_H_DIP, st.window_scale, 300);
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam >> 16) & 0xFFFF) as u32;
            let new_scale = (new_dpi as f32 / 96.0).max(1.0);
            let suggested = &*(lparam as *const RECT);
            {
                let mut st = inner_rc.borrow_mut();
                st.window_scale = new_scale;
                st.recompute_toolbar_layout();
                st.dirty = true;
            }
            SetWindowPos(
                hwnd,
                ptr::null_mut(),
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            apply_scrollbars(&inner_rc);
            sync_inline_editor(&inner_rc);
            invalidate_hwnd(hwnd);
            0
        }
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as i32;
            let h = ((lparam >> 16) & 0xFFFF) as i32;
            if w > 0 && h > 0 {
                let nested = {
                    let mut st = inner_rc.borrow_mut();
                    st.client_w_px = w;
                    st.client_h_px = h;
                    st.recompute_toolbar_layout();
                    st.clamp_scroll();
                    st.dirty = true;
                    st.updating_scrollbars
                };
                if !nested {
                    apply_scrollbars(&inner_rc);
                    sync_inline_editor(&inner_rc);
                    invalidate_hwnd(hwnd);
                }
            }
            0
        }
        WM_VSCROLL => {
            let committed = commit_inline_text_if_active(&inner_rc);
            let code = (wparam & 0xFFFF) as i32;
            let mut si: SCROLLINFO = std::mem::zeroed();
            si.cbSize = size_of::<SCROLLINFO>() as u32;
            si.fMask = SIF_TRACKPOS;
            GetScrollInfo(hwnd, SB_VERT, &mut si);

            let scrolled = {
                let mut st = inner_rc.borrow_mut();
                st.dbl_click.cancel();
                let line = dip_to_px(40.0, st.window_scale, 32);
                let page = st.viewport_height_px();
                let (_, img_h) = st.content_size_px();
                let next = match code {
                    SB_LINEUP => st.scroll_y_px - line,
                    SB_LINEDOWN => st.scroll_y_px + line,
                    SB_PAGEUP => st.scroll_y_px - page,
                    SB_PAGEDOWN => st.scroll_y_px + page,
                    SB_TOP => 0,
                    SB_BOTTOM => img_h,
                    SB_THUMBTRACK | SB_THUMBPOSITION => si.nTrackPos,
                    _ => st.scroll_y_px,
                };
                let clamped = clamp_scroll_offset(next, img_h, page);
                if clamped != st.scroll_y_px {
                    st.scroll_y_px = clamped;
                    st.dirty = true;
                    true
                } else {
                    false
                }
            };
            if scrolled {
                apply_scrollbars(&inner_rc);
            }
            if scrolled || committed {
                invalidate_hwnd(hwnd);
            }
            0
        }
        WM_HSCROLL => {
            let committed = commit_inline_text_if_active(&inner_rc);
            let code = (wparam & 0xFFFF) as i32;
            let mut si: SCROLLINFO = std::mem::zeroed();
            si.cbSize = size_of::<SCROLLINFO>() as u32;
            si.fMask = SIF_TRACKPOS;
            GetScrollInfo(hwnd, SB_HORZ, &mut si);

            let scrolled = {
                let mut st = inner_rc.borrow_mut();
                st.dbl_click.cancel();
                let line = dip_to_px(40.0, st.window_scale, 32);
                let page = st.client_w_px;
                let (img_w, _) = st.content_size_px();
                let next = match code {
                    SB_LINELEFT => st.scroll_x_px - line,
                    SB_LINERIGHT => st.scroll_x_px + line,
                    SB_PAGELEFT => st.scroll_x_px - page,
                    SB_PAGERIGHT => st.scroll_x_px + page,
                    SB_THUMBTRACK | SB_THUMBPOSITION => si.nTrackPos,
                    _ => st.scroll_x_px,
                };
                let clamped = clamp_scroll_offset(next, img_w, page);
                if clamped != st.scroll_x_px {
                    st.scroll_x_px = clamped;
                    st.dirty = true;
                    true
                } else {
                    false
                }
            };
            if scrolled {
                apply_scrollbars(&inner_rc);
            }
            if scrolled || committed {
                invalidate_hwnd(hwnd);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let committed = commit_inline_text_if_active(&inner_rc);
            let delta = (((wparam >> 16) & 0xFFFF) as u16 as i16) as i32;
            let shift = (wparam & MK_SHIFT_FLAG) != 0;
            let scrolled = {
                let mut st = inner_rc.borrow_mut();
                st.dbl_click.cancel();
                let step = dip_to_px(96.0, st.window_scale, 64);
                let offset = -(delta * step) / 120;
                if shift {
                    let (img_w, _) = st.content_size_px();
                    let next = clamp_scroll_offset(st.scroll_x_px + offset, img_w, st.client_w_px);
                    if next != st.scroll_x_px {
                        st.scroll_x_px = next;
                        st.dirty = true;
                        true
                    } else {
                        false
                    }
                } else {
                    let (_, img_h) = st.content_size_px();
                    let next = clamp_scroll_offset(
                        st.scroll_y_px + offset,
                        img_h,
                        st.viewport_height_px(),
                    );
                    if next != st.scroll_y_px {
                        st.scroll_y_px = next;
                        st.dirty = true;
                        true
                    } else {
                        false
                    }
                }
            };
            if scrolled {
                apply_scrollbars(&inner_rc);
            }
            if scrolled || committed {
                invalidate_hwnd(hwnd);
            }
            0
        }
        WM_MOUSEHWHEEL => {
            let committed = commit_inline_text_if_active(&inner_rc);
            let delta = (((wparam >> 16) & 0xFFFF) as u16 as i16) as i32;
            let scrolled = {
                let mut st = inner_rc.borrow_mut();
                st.dbl_click.cancel();
                let step = dip_to_px(96.0, st.window_scale, 64);
                let offset = (delta * step) / 120;
                let (img_w, _) = st.content_size_px();
                let next = clamp_scroll_offset(st.scroll_x_px + offset, img_w, st.client_w_px);
                if next != st.scroll_x_px {
                    st.scroll_x_px = next;
                    st.dirty = true;
                    true
                } else {
                    false
                }
            };
            if scrolled {
                apply_scrollbars(&inner_rc);
            }
            if scrolled || committed {
                invalidate_hwnd(hwnd);
            }
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
                windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
                windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                let cursor_id = inner_rc
                    .try_borrow()
                    .map(|st| {
                        if pt.y < st.toolbar_bar_height_px() {
                            IDC_ARROW
                        } else {
                            match st.canvas.tool() {
                                Some(Tool::Text) => IDC_IBEAM,
                                Some(_) => IDC_CROSS,
                                None => IDC_ARROW,
                            }
                        }
                    })
                    .unwrap_or(IDC_ARROW);
                SetCursor(LoadCursorW(ptr::null_mut(), cursor_id));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                if let Ok(mut st) = inner_rc.try_borrow_mut() {
                    if st.dirty || st.surface.is_none() {
                        st.render_frame();
                    }
                    if let Some(surface) = &st.surface {
                        surface.blit_to(hdc, 0, 0);
                    }
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            SetFocus(hwnd);

            let (
                toolbar_action,
                need_scrollbars,
                need_sync_inline,
                need_invalidate,
                should_capture,
            ) = {
                let mut st = inner_rc.borrow_mut();
                st.sync_edit_text_to_canvas();
                if y_px < st.toolbar_bar_height_px() {
                    st.dbl_click.cancel();
                    let host_dip =
                        PointF::new(x_px as f32 / st.window_scale, y_px as f32 / st.window_scale);
                    if let Some(kind) = st.toolbar_layout.hit_test(host_dip).map(|i| i.kind) {
                        let ev = st.toolbar_model.click_item(kind);
                        match ev {
                            ToolbarEvent::ToolChanged(tool) => {
                                st.canvas.set_tool(tool);
                                st.recompute_toolbar_layout();
                                st.dirty = true;
                                (None, true, true, true, false)
                            }
                            ToolbarEvent::StyleChanged => {
                                let color = st.toolbar_model.color();
                                let size = st.toolbar_model.size;
                                let rmode = st.toolbar_model.redaction_mode;
                                st.canvas.set_style(color, size, rmode);
                                st.recompute_toolbar_layout();
                                st.dirty = true;
                                (None, false, true, true, false)
                            }
                            ToolbarEvent::Action(act) => (Some(act), false, false, false, false),
                            ToolbarEvent::None => (None, false, false, false, false),
                        }
                    } else {
                        (None, false, false, false, false)
                    }
                } else {
                    let canvas_pt = st.client_px_to_canvas_dip(x_px, y_px);
                    let was_editing_text = st.canvas.is_editing_text();
                    let click_count = if was_editing_text {
                        st.dbl_click.cancel();
                        if msg == WM_LBUTTONDBLCLK {
                            2
                        } else {
                            1
                        }
                    } else {
                        st.dbl_click.on_button_down(
                            msg == WM_LBUTTONDBLCLK,
                            GetMessageTime() as u32,
                            GetDoubleClickTime(),
                            0,
                            canvas_pt,
                        )
                    };
                    let sz = st.canvas.content().logical_size();
                    let inside_image =
                        RectF::new(0.0, 0.0, sz.width, sz.height).contains(canvas_pt);
                    let confirmed = {
                        let EditorInner {
                            canvas,
                            text_rasterizer,
                            ..
                        } = &mut *st;
                        click_count >= 2
                            && inside_image
                            && canvas.try_double_click_confirm(canvas_pt, text_rasterizer)
                    };
                    if confirmed {
                        st.dragging_canvas = false;
                        st.drag_origin = None;
                        (Some(ToolbarAction::Done), false, false, false, false)
                    } else {
                        let EditorInner {
                            canvas,
                            text_rasterizer,
                            ..
                        } = &mut *st;
                        let changed = canvas.mouse_down(canvas_pt, click_count, text_rasterizer);
                        let capture = !st.canvas.is_editing_text();
                        if capture {
                            st.dragging_canvas = true;
                            st.drag_origin = Some(canvas_pt);
                        } else {
                            st.dragging_canvas = false;
                            st.drag_origin = None;
                        }
                        if changed {
                            st.dirty = true;
                        }
                        (None, false, true, changed, capture)
                    }
                }
            };

            if should_capture {
                SetCapture(hwnd);
            }
            if need_scrollbars {
                apply_scrollbars(&inner_rc);
            }
            if need_sync_inline {
                sync_inline_editor(&inner_rc);
            }
            if need_invalidate {
                invalidate_hwnd(hwnd);
            }

            if let Some(action) = toolbar_action {
                match action {
                    ToolbarAction::Undo => {
                        let changed = {
                            let mut st = inner_rc.borrow_mut();
                            let ok = st.canvas.undo();
                            if ok {
                                st.dirty = true;
                            }
                            ok
                        };
                        if changed {
                            sync_inline_editor(&inner_rc);
                            invalidate_hwnd(hwnd);
                        }
                    }
                    ToolbarAction::Redo => {
                        let changed = {
                            let mut st = inner_rc.borrow_mut();
                            let ok = st.canvas.redo();
                            if ok {
                                st.dirty = true;
                            }
                            ok
                        };
                        if changed {
                            sync_inline_editor(&inner_rc);
                            invalidate_hwnd(hwnd);
                        }
                    }
                    ToolbarAction::Cancel => {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    ToolbarAction::Save => export_and_close(&inner_rc, ExportAction::Save),
                    ToolbarAction::Done => export_and_close(&inner_rc, ExportAction::Done),
                    ToolbarAction::LongCapture | ToolbarAction::StartScroll => {}
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let dirty_hwnd = {
                let mut st = inner_rc.borrow_mut();
                if st.dragging_canvas {
                    let shift = (wparam & MK_SHIFT_FLAG) != 0
                        || (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                    let canvas_pt = st.client_px_to_canvas_dip(x_px, y_px);
                    if let Some(origin) = st.drag_origin {
                        if origin.distance_to(canvas_pt) >= 4.0 {
                            st.dbl_click.cancel();
                        }
                    }
                    if st.canvas.mouse_move(canvas_pt, shift) {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(h) = dirty_hwnd {
                invalidate_hwnd(h);
            }
            0
        }
        WM_LBUTTONUP => {
            let (x_px, y_px) = decode_lparam_point(lparam);
            let (was_dragging, dirty_hwnd) = {
                let mut st = inner_rc.borrow_mut();
                let prev = st.dragging_canvas;
                st.dragging_canvas = false;
                st.drag_origin = None;
                let dirty = if prev {
                    let canvas_pt = st.client_px_to_canvas_dip(x_px, y_px);
                    if st.canvas.mouse_up(canvas_pt) {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                } else {
                    None
                };
                (prev, dirty)
            };
            if was_dragging {
                ReleaseCapture();
            }
            if let Some(h) = dirty_hwnd {
                invalidate_hwnd(h);
            }
            0
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut st) = inner_rc.try_borrow_mut() {
                st.dragging_canvas = false;
                st.drag_origin = None;
            }
            0
        }
        WM_KEYDOWN => {
            {
                let mut st = inner_rc.borrow_mut();
                if st.canvas.is_editing_text() {
                    return 0;
                }
                st.dbl_click.cancel();
            }
            let vk = wparam as u16;
            let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
            let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;

            if ctrl {
                match vk {
                    0x5A => {
                        // Ctrl+Z / Ctrl+Shift+Z
                        let changed = {
                            let mut st = inner_rc.borrow_mut();
                            let ok = if shift {
                                st.canvas.redo()
                            } else {
                                st.canvas.undo()
                            };
                            if ok {
                                st.dirty = true;
                            }
                            ok
                        };
                        if changed {
                            sync_inline_editor(&inner_rc);
                            invalidate_hwnd(hwnd);
                        }
                        return 0;
                    }
                    0x59 => {
                        // Ctrl+Y -> Redo
                        let changed = {
                            let mut st = inner_rc.borrow_mut();
                            let ok = st.canvas.redo();
                            if ok {
                                st.dirty = true;
                            }
                            ok
                        };
                        if changed {
                            sync_inline_editor(&inner_rc);
                            invalidate_hwnd(hwnd);
                        }
                        return 0;
                    }
                    0x43 => {
                        // Ctrl+C -> Copy
                        export_and_close(&inner_rc, ExportAction::Copy);
                        return 0;
                    }
                    0x53 => {
                        // Ctrl+S -> Save
                        export_and_close(&inner_rc, ExportAction::Save);
                        return 0;
                    }
                    0x57 => {
                        // Ctrl+W -> Close
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        return 0;
                    }
                    _ => {}
                }
            }

            let step = if shift { 10.0 } else { 1.0 };
            let dirty_hwnd = match vk {
                VK_ESCAPE => {
                    // Match macOS EditorWindow.swift: Esc only deselects the active annotation
                    // so a user never loses a stitched long screenshot accidentally.
                    let mut st = inner_rc.borrow_mut();
                    if st.canvas.deselect() {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                }
                VK_RETURN => {
                    export_and_close(&inner_rc, ExportAction::Done);
                    None
                }
                VK_DELETE | VK_BACK => {
                    let mut st = inner_rc.borrow_mut();
                    if st.canvas.delete_selected() {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                }
                VK_LEFT => {
                    let mut st = inner_rc.borrow_mut();
                    if st.canvas.nudge_selected(-step, 0.0) {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                }
                VK_RIGHT => {
                    let mut st = inner_rc.borrow_mut();
                    if st.canvas.nudge_selected(step, 0.0) {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                }
                VK_UP => {
                    let mut st = inner_rc.borrow_mut();
                    if st.canvas.nudge_selected(0.0, -step) {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                }
                VK_DOWN => {
                    let mut st = inner_rc.borrow_mut();
                    if st.canvas.nudge_selected(0.0, step) {
                        Some(st.mark_dirty())
                    } else {
                        None
                    }
                }
                _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
            };
            if let Some(h) = dirty_hwnd {
                invalidate_hwnd(h);
            }
            0
        }
        WM_COMMAND => {
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            let ctrl_hwnd = lparam as HWND;
            if code == EN_CHANGE {
                let matches = {
                    let mut st = inner_rc.borrow_mut();
                    let ok = st
                        .inline_edit
                        .as_ref()
                        .is_some_and(|e| e.hwnd() == ctrl_hwnd && !e.is_suppressing_change());
                    if ok {
                        st.sync_edit_text_to_canvas();
                        st.dirty = true;
                    }
                    ok
                };
                if matches {
                    sync_inline_editor(&inner_rc);
                    invalidate_hwnd(hwnd);
                }
            }
            0
        }
        WM_CTLCOLOREDIT => {
            if let Some(color) = edit_color.get() {
                return apply_ctlcolor(wparam as HDC, color);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_INLINE_EDIT_COMMIT => {
            {
                let mut st = inner_rc.borrow_mut();
                st.sync_edit_text_to_canvas();
                let _ = st.canvas.commit_text();
                st.dirty = true;
            }
            sync_inline_editor(&inner_rc);
            invalidate_hwnd(hwnd);
            0
        }
        WM_INLINE_EDIT_REPAINT_BG => {
            if let Ok(mut st) = inner_rc.try_borrow_mut() {
                st.dirty = true;
                if let Some(edit) = &st.inline_edit {
                    edit.invalidate_backdrop();
                }
            }
            0
        }
        WM_CLOSE => {
            // Bind outside `if let` so the RefMut drops strictly BEFORE `edit.destroy()`.
            let edit = inner_rc.borrow_mut().inline_edit.take();
            if let Some(edit) = edit {
                edit.destroy();
            }
            edit_color.set(None);
            DestroyWindow(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
