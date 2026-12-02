//! Scrolling capture session UI & background capture loop:
//! click-through red dashed `BorderWindow` (`WDA_EXCLUDEFROMCAPTURE`), draggable floating
//! `ScrollPanel` (live bottom-aligned 300ms-throttled stitched preview, pixel height badge,
//! warning banner, mode hint, Cancel/Done buttons), global `Enter` hotkey, and manual/auto scroll
//! capture execution.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::mem::size_of;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use minishot_canvas::MonitorInfo;
use minishot_core::stitch::{
    GrayFrame, StitchConfig, StitchPipeline, StitchStepResult, AUTO_STEP_FRACTION,
    AUTO_WHEEL_CHUNKS, AUTO_WHEEL_CHUNK_DELAY_MS, AUTO_WHEEL_POST_DELAY_MS, DEFAULT_SAMPLE_WIDTH,
    MANUAL_POLL_INTERVAL_MS, PREVIEW_THROTTLE_MS, PREVIEW_WIDTH_DIP, STABLE_DIFF_THRESHOLD,
    STABLE_MAX_POLLS, STABLE_POLL_INTERVAL_MS, STARTUP_SETTLE_MS,
};
use minishot_core::{KeyCombo, Modifiers, PointI, RectI, RgbaImage, ScrollMode};
use minishot_win_platform::capture::{exclude_window_from_capture, RegionGrabber};
use minishot_win_platform::dialog::show_error;
use minishot_win_platform::hotkeys::{register_hotkey, unregister_hotkey, HOTKEY_ID_SCROLL_DONE};
use minishot_win_platform::scroll_input::{move_cursor_px, send_chunked_scroll};
use minishot_win_platform::{to_wide_null, PlatformError};
use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Rect, Stroke, StrokeDash, Transform};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
    SetBkColor, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, FF_SWISS, FW_MEDIUM, FW_NORMAL, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, LoadCursorW,
    PostMessageW, RegisterClassExW, SendMessageW, SetTimer, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, GWLP_USERDATA, IDC_ARROW,
    SW_SHOWNOACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_ERASEBKGND,
    WM_NCDESTROY, WM_PAINT, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

const SS_LEFT_STYLE: u32 = 0x0000;

use crate::common::{
    compute_auto_wheel_delta, compute_border_window_rect, compute_scroll_panel_rect, dip_to_px,
    AutoScrollDecision, AutoScrollTracker,
};
use crate::dib::DibSurface;

const BORDER_CLASS_NAME: &str = "MiniShotScrollBorder";
const PANEL_CLASS_NAME: &str = "MiniShotScrollPanel";
static REGISTER_SCROLL_CLASSES: Once = Once::new();

const TIMER_SETTLE: usize = 1;
const TIMER_MANUAL_POLL: usize = 2;

const ID_BTN_CANCEL: usize = 201;
const ID_BTN_DONE: usize = 202;

const WM_SCROLL_WORKER_UPDATE: u32 = WM_APP + 50;

pub struct ScrollResult {
    pub image: RgbaImage,
    pub scale: f32,
}

struct WorkerUpdate {
    status: Option<String>,
    warning: Option<Option<String>>,
    preview: Option<RgbaImage>,
    auto_finish: bool,
}

struct PanelLayout {
    preview_rect: RECT,
    preview_w_px: u32,
    preview_h_px: u32,
}

struct ScrollSessionInner {
    owner_hwnd: HWND,
    border_hwnd: HWND,
    panel_hwnd: HWND,
    status_hwnd: HWND,
    warning_hwnd: HWND,
    hint_hwnd: HWND,
    font_regular: HFONT,
    font_medium: HFONT,
    font_small: HFONT,
    panel_bg_brush: HBRUSH,
    preview_bg_brush: HBRUSH,
    layout: PanelLayout,
    preview_surface: Option<DibSurface>,
    selection_px: RectI,
    scale: f32,
    mode: ScrollMode,
    grabber: Option<RegionGrabber>,
    pipeline: Arc<Mutex<Option<StitchPipeline>>>,
    worker_updates: Arc<Mutex<VecDeque<WorkerUpdate>>>,
    stop_flag: Arc<AtomicBool>,
    last_preview: Instant,
    on_finish: Option<Box<dyn FnOnce(Option<ScrollResult>)>>,
    finished: bool,
    done_hotkey_registered: bool,
}

pub struct ScrollSessionHost {
    inner: Rc<RefCell<ScrollSessionInner>>,
}

impl ScrollSessionHost {
    pub fn start(
        owner_hwnd: HWND,
        monitor: MonitorInfo,
        selection_px: RectI,
        mode: ScrollMode,
        on_finish: Box<dyn FnOnce(Option<ScrollResult>)>,
    ) -> Result<Self, PlatformError> {
        if selection_px.is_empty() {
            return Err(PlatformError::Capture(
                "scroll capture region must be non-empty".to_string(),
            ));
        }

        register_scroll_classes()?;
        let scale = if monitor.scale > 0.0 {
            monitor.scale
        } else {
            1.0
        };

        let border_hwnd = create_border_window(selection_px, scale)?;

        // Compute DPI-scaled floating panel layout.
        let margin = dip_to_px(10.0, scale, 8);
        let gap = dip_to_px(8.0, scale, 6);
        let preview_w_px = dip_to_px(PREVIEW_WIDTH_DIP, scale, 160);
        let sel_h_dip = (selection_px.height as f32) / scale;
        let preview_h_dip = (sel_h_dip * 0.6).clamp(160.0, 320.0);
        let preview_h_px = dip_to_px(preview_h_dip, scale, 120);
        let status_h = dip_to_px(20.0, scale, 18);
        let warning_h = dip_to_px(32.0, scale, 26);
        let hint_h = dip_to_px(34.0, scale, 28);
        let btn_h = dip_to_px(28.0, scale, 24);

        let client_w = preview_w_px + margin * 2;
        let y_preview = margin;
        let y_status = y_preview + preview_h_px + gap;
        let y_warning = y_status + status_h + dip_to_px(4.0, scale, 3);
        let y_hint = y_warning + warning_h + dip_to_px(4.0, scale, 3);
        let y_buttons = y_hint + hint_h + gap;
        let client_h = y_buttons + btn_h + margin;

        let panel_style = WS_POPUP | WS_CAPTION | WS_BORDER | WS_CLIPCHILDREN;
        let panel_ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let dpi = (scale * 96.0).round().max(96.0) as u32;
        let mut adj = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        unsafe {
            AdjustWindowRectExForDpi(&mut adj, panel_style, 0, panel_ex_style, dpi);
        }
        let outer_w = adj.right - adj.left;
        let outer_h = adj.bottom - adj.top;
        let panel_rect =
            compute_scroll_panel_rect(selection_px, monitor.work_area_px, outer_w, outer_h, scale);

        let panel_class = to_wide_null(PANEL_CLASS_NAME);
        let panel_title = to_wide_null("长截图");
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

        let panel_hwnd = unsafe {
            CreateWindowExW(
                panel_ex_style,
                panel_class.as_ptr(),
                panel_title.as_ptr(),
                panel_style,
                panel_rect.x,
                panel_rect.y,
                panel_rect.width,
                panel_rect.height,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if panel_hwnd.is_null() {
            unsafe {
                DestroyWindow(border_hwnd);
            }
            return Err(PlatformError::Capture(
                "CreateWindowExW failed for ScrollPanel".to_string(),
            ));
        }

        let _ = exclude_window_from_capture(panel_hwnd);

        let font_regular = create_ui_font(12.0, scale, FW_NORMAL as i32);
        let font_medium = create_ui_font(12.5, scale, FW_MEDIUM as i32);
        let font_small = create_ui_font(11.0, scale, FW_NORMAL as i32);
        let panel_bg_brush = unsafe { CreateSolidBrush(rgb_colorref(248, 248, 250)) };
        let preview_bg_brush = unsafe { CreateSolidBrush(rgb_colorref(36, 36, 40)) };

        let status_hwnd = create_static_label(
            panel_hwnd,
            "准备中…",
            margin,
            y_status,
            preview_w_px,
            status_h,
            font_medium,
        );
        let warning_hwnd = create_static_label(
            panel_hwnd,
            "",
            margin,
            y_warning,
            preview_w_px,
            warning_h,
            font_small,
        );
        let initial_hint = match mode {
            ScrollMode::Manual => "请向下滚动页面\n完成后按回车或点「完成」",
            ScrollMode::Auto => "正在自动滚动，请不要移动鼠标\n按回车或点「完成」停止",
        };
        let hint_hwnd = create_static_label(
            panel_hwnd,
            initial_hint,
            margin,
            y_hint,
            preview_w_px,
            hint_h,
            font_small,
        );

        let btn_gap = dip_to_px(8.0, scale, 6);
        let btn_w = (preview_w_px - btn_gap) / 2;
        create_button(
            panel_hwnd,
            "取消",
            margin,
            y_buttons,
            btn_w,
            btn_h,
            ID_BTN_CANCEL,
            BS_PUSHBUTTON as u32,
            font_regular,
        );
        create_button(
            panel_hwnd,
            "完成",
            margin + btn_w + btn_gap,
            y_buttons,
            preview_w_px - btn_w - btn_gap,
            btn_h,
            ID_BTN_DONE,
            BS_DEFPUSHBUTTON as u32,
            font_regular,
        );

        let enter_combo = KeyCombo {
            vk: VK_RETURN as u32,
            modifiers: Modifiers::NONE,
            display: "Enter".to_string(),
        };
        let done_hotkey_registered =
            register_hotkey(owner_hwnd, HOTKEY_ID_SCROLL_DONE, &enter_combo).is_ok();

        let inner = Rc::new(RefCell::new(ScrollSessionInner {
            owner_hwnd,
            border_hwnd,
            panel_hwnd,
            status_hwnd,
            warning_hwnd,
            hint_hwnd,
            font_regular,
            font_medium,
            font_small,
            panel_bg_brush,
            preview_bg_brush,
            layout: PanelLayout {
                preview_rect: RECT {
                    left: margin,
                    top: y_preview,
                    right: margin + preview_w_px,
                    bottom: y_preview + preview_h_px,
                },
                preview_w_px: preview_w_px as u32,
                preview_h_px: preview_h_px as u32,
            },
            preview_surface: None,
            selection_px,
            scale,
            mode,
            grabber: None,
            pipeline: Arc::new(Mutex::new(None)),
            worker_updates: Arc::new(Mutex::new(VecDeque::new())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            last_preview: Instant::now() - Duration::from_secs(10),
            on_finish: Some(on_finish),
            finished: false,
            done_hotkey_registered,
        }));

        let panel_ctx = Box::new(Rc::clone(&inner));
        unsafe {
            SetWindowLongPtrW(panel_hwnd, GWLP_USERDATA, Box::into_raw(panel_ctx) as isize);
            ShowWindow(border_hwnd, SW_SHOWNOACTIVATE);
            ShowWindow(panel_hwnd, SW_SHOWNOACTIVATE);
            // Wait 150ms so border and panel settle before capturing the first frame.
            SetTimer(panel_hwnd, TIMER_SETTLE, STARTUP_SETTLE_MS as u32, None);
        }

        Ok(Self { inner })
    }

    /// Ends the scrolling session. When `cancelled` is `false`, delivers the stitched `RgbaImage`
    /// (if at least one frame was captured); when `true`, discards the capture.
    pub fn finish(&mut self, cancelled: bool) {
        finish_session(&self.inner, cancelled);
    }
}

impl Drop for ScrollSessionHost {
    fn drop(&mut self) {
        finish_session(&self.inner, true);
    }
}

fn finish_session(session: &Rc<RefCell<ScrollSessionInner>>, cancelled: bool) {
    let extracted = {
        let mut inner = session.borrow_mut();
        if inner.finished {
            return;
        }
        inner.finished = true;
        inner.stop_flag.store(true, Ordering::SeqCst);

        let panel_hwnd = inner.panel_hwnd;
        let border_hwnd = inner.border_hwnd;
        let owner_hwnd = inner.owner_hwnd;
        let done_hotkey_registered = inner.done_hotkey_registered;
        inner.done_hotkey_registered = false;
        inner.panel_hwnd = ptr::null_mut();
        inner.border_hwnd = ptr::null_mut();

        unsafe {
            if !panel_hwnd.is_null() {
                KillTimer(panel_hwnd, TIMER_SETTLE);
                KillTimer(panel_hwnd, TIMER_MANUAL_POLL);
            }
            if done_hotkey_registered {
                unregister_hotkey(owner_hwnd, HOTKEY_ID_SCROLL_DONE);
            }
        }

        let result = if cancelled {
            None
        } else {
            inner
                .pipeline
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().and_then(|p| p.make_image(1.0)))
                .map(|image| ScrollResult {
                    image,
                    scale: inner.scale,
                })
        };

        let on_finish = inner.on_finish.take();
        (border_hwnd, panel_hwnd, on_finish, result)
    };

    let (border_hwnd, panel_hwnd, on_finish, result) = extracted;
    unsafe {
        if !border_hwnd.is_null() {
            DestroyWindow(border_hwnd);
        }
        if !panel_hwnd.is_null() {
            DestroyWindow(panel_hwnd);
        }
    }
    if let Some(cb) = on_finish {
        cb(result);
    }
}

fn set_label_text_hwnd(hwnd: HWND, text: &str) {
    if !hwnd.is_null() {
        let wide = to_wide_null(text);
        unsafe {
            SetWindowTextW(hwnd, wide.as_ptr());
        }
    }
}

impl ScrollSessionInner {
    fn update_preview_image(&mut self, thumb: &RgbaImage) {
        match &mut self.preview_surface {
            Some(surf) => surf.copy_from_rgba(thumb),
            None => {
                if let Some(mut surf) = DibSurface::new(thumb.width(), thumb.height()) {
                    surf.copy_from_rgba(thumb);
                    self.preview_surface = Some(surf);
                }
            }
        }
        if !self.panel_hwnd.is_null() {
            unsafe {
                InvalidateRect(self.panel_hwnd, &self.layout.preview_rect, 0);
            }
        }
    }

    fn maybe_refresh_preview(&mut self, force: bool) {
        if !force && self.last_preview.elapsed() < Duration::from_millis(PREVIEW_THROTTLE_MS) {
            return;
        }
        let thumb = self.pipeline.lock().ok().and_then(|guard| {
            let p = guard.as_ref()?;
            let w = p.width().max(1) as f32;
            let s = (self.layout.preview_w_px as f32 / w).min(1.0);
            p.make_image(s)
        });
        if let Some(img) = thumb {
            self.last_preview = Instant::now();
            self.update_preview_image(&img);
        }
    }
}

fn handle_settle_timer(session: &Rc<RefCell<ScrollSessionInner>>) {
    let init_info = {
        let inner = session.borrow();
        if inner.finished {
            return;
        }
        unsafe {
            KillTimer(inner.panel_hwnd, TIMER_SETTLE);
        }
        (
            inner.selection_px,
            inner.mode,
            inner.scale,
            inner.panel_hwnd,
            inner.layout.preview_w_px,
            Arc::clone(&inner.pipeline),
            Arc::clone(&inner.worker_updates),
            Arc::clone(&inner.stop_flag),
        )
    };

    let (
        selection_px,
        mode,
        scale,
        panel_hwnd,
        preview_w_px,
        pipeline_arc,
        worker_updates,
        stop_flag,
    ) = init_info;

    let grabber = match RegionGrabber::new(selection_px) {
        Ok(g) => g,
        Err(err) => {
            finish_session(session, true);
            show_error(ptr::null_mut(), "长截图失败", &err.to_string());
            return;
        }
    };

    let first = match grabber.capture() {
        Ok(img) => img,
        Err(err) => {
            finish_session(session, true);
            show_error(ptr::null_mut(), "长截图失败", &err.to_string());
            return;
        }
    };

    let Some(pipeline) = StitchPipeline::new(first, StitchConfig::default()) else {
        finish_session(session, true);
        show_error(ptr::null_mut(), "长截图失败", "无法初始化拼接引擎。");
        return;
    };

    let initial_height = pipeline.total_height();
    if let Ok(mut guard) = pipeline_arc.lock() {
        *guard = Some(pipeline);
    }

    let (status_hwnd, auto_grabber) = {
        let mut inner = session.borrow_mut();
        if inner.finished {
            return;
        }
        inner.maybe_refresh_preview(true);
        let status_hwnd = inner.status_hwnd;
        if mode == ScrollMode::Manual {
            inner.grabber = Some(grabber);
            unsafe {
                SetTimer(
                    inner.panel_hwnd,
                    TIMER_MANUAL_POLL,
                    MANUAL_POLL_INTERVAL_MS as u32,
                    None,
                );
            }
            (status_hwnd, None)
        } else {
            (status_hwnd, Some(grabber))
        }
    };

    // Update static label strictly outside RefCell borrow so synchronous WM_CTLCOLORSTATIC succeeds.
    set_label_text_hwnd(status_hwnd, &format!("已拼接 {initial_height} 像素"));

    let Some(grabber) = auto_grabber else {
        return;
    };

    // Auto mode: warp cursor to capture center and run the non-blocking worker loop.
    let center_x = selection_px.x + selection_px.width / 2;
    let center_y = selection_px.y + selection_px.height / 2;
    move_cursor_px(center_x, center_y);

    let panel_hwnd_raw = panel_hwnd as isize;
    thread::spawn(move || {
        run_auto_scroll_worker(
            grabber,
            pipeline_arc,
            worker_updates,
            stop_flag,
            panel_hwnd_raw,
            selection_px,
            scale,
            preview_w_px,
        );
    });
}

fn handle_manual_poll_timer(session: &Rc<RefCell<ScrollSessionInner>>) {
    let mut limit_reached = false;
    let mut status_update: Option<(HWND, String)> = None;
    let mut warning_update: Option<(HWND, &'static str)> = None;
    {
        let mut inner = session.borrow_mut();
        if inner.finished {
            return;
        }
        let Some(grabber) = inner.grabber.as_ref() else {
            return;
        };
        let Ok(frame) = grabber.capture() else {
            return;
        };
        let step = {
            let Ok(mut guard) = inner.pipeline.lock() else {
                return;
            };
            let Some(pipeline) = guard.as_mut() else {
                return;
            };
            pipeline.process_frame(frame, None)
        };

        let status_hwnd = inner.status_hwnd;
        let warning_hwnd = inner.warning_hwnd;
        match step {
            StitchStepResult::Appended { total_height, .. } => {
                warning_update = Some((warning_hwnd, ""));
                status_update = Some((status_hwnd, format!("已拼接 {total_height} 像素")));
                inner.maybe_refresh_preview(false);
            }
            StitchStepResult::Failed => {
                warning_update = Some((warning_hwnd, "滚动太快了，请往回滚一点再慢慢滚"));
            }
            StitchStepResult::Backward => {
                warning_update = Some((warning_hwnd, "只支持向下滚动"));
            }
            StitchStepResult::LimitReached { total_height } => {
                status_update = Some((status_hwnd, format!("已拼接 {total_height} 像素")));
                warning_update = Some((warning_hwnd, "已达到最大拼接高度"));
                limit_reached = true;
            }
            StitchStepResult::Unchanged => {}
        }
    }

    if let Some((h, txt)) = warning_update {
        set_label_text_hwnd(h, txt);
    }
    if let Some((h, txt)) = status_update {
        set_label_text_hwnd(h, &txt);
    }
    if limit_reached {
        finish_session(session, false);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_auto_scroll_worker(
    grabber: RegionGrabber,
    pipeline_arc: Arc<Mutex<Option<StitchPipeline>>>,
    worker_updates: Arc<Mutex<VecDeque<WorkerUpdate>>>,
    stop_flag: Arc<AtomicBool>,
    panel_hwnd_raw: isize,
    selection_px: RectI,
    scale: f32,
    preview_w_px: u32,
) {
    let center_x = selection_px.x + selection_px.width / 2;
    let center_y = selection_px.y + selection_px.height / 2;
    let hint_px = ((selection_px.height as f32) * AUTO_STEP_FRACTION)
        .round()
        .max(1.0) as usize;
    let mut tracker = AutoScrollTracker::new();
    let mut last_preview = Instant::now() - Duration::from_secs(10);

    while !stop_flag.load(Ordering::SeqCst) {
        let total_delta = compute_auto_wheel_delta(selection_px.height, scale, tracker.wheel_sign);
        if !send_chunked_scroll(
            center_x,
            center_y,
            total_delta,
            AUTO_WHEEL_CHUNKS,
            AUTO_WHEEL_CHUNK_DELAY_MS,
            AUTO_WHEEL_POST_DELAY_MS,
            &stop_flag,
        ) {
            break;
        }

        let Some(frame) = wait_for_stable_frame(&grabber, &stop_flag) else {
            if !stop_flag.load(Ordering::SeqCst) {
                post_worker_update(
                    panel_hwnd_raw as HWND,
                    &worker_updates,
                    WorkerUpdate {
                        status: None,
                        warning: None,
                        preview: None,
                        auto_finish: true,
                    },
                );
            }
            break;
        };
        if stop_flag.load(Ordering::SeqCst) {
            break;
        }

        let (step, appended_count, total_height, preview) = {
            let Ok(mut guard) = pipeline_arc.lock() else {
                break;
            };
            let Some(pipeline) = guard.as_mut() else {
                break;
            };
            let step = pipeline.process_frame(frame, Some(hint_px));
            let count = pipeline.appended_count();
            let total_h = pipeline.total_height();
            let thumb = if matches!(step, StitchStepResult::Appended { .. })
                && last_preview.elapsed() >= Duration::from_millis(PREVIEW_THROTTLE_MS)
            {
                let s = (preview_w_px as f32 / pipeline.width().max(1) as f32).min(1.0);
                let img = pipeline.make_image(s);
                if img.is_some() {
                    last_preview = Instant::now();
                }
                img
            } else {
                None
            };
            (step, count, total_h, thumb)
        };

        let decision = tracker.on_step(step, appended_count);
        let auto_finish = decision == AutoScrollDecision::StopAndFinish;

        let update = match step {
            StitchStepResult::Appended { .. } => WorkerUpdate {
                status: Some(format!("已拼接 {total_height} 像素")),
                warning: Some(None),
                preview,
                auto_finish,
            },
            StitchStepResult::Failed => WorkerUpdate {
                status: None,
                warning: Some(Some("对不齐，正在重试".to_string())),
                preview: None,
                auto_finish,
            },
            StitchStepResult::LimitReached { .. } => WorkerUpdate {
                status: Some(format!("已拼接 {total_height} 像素")),
                warning: Some(Some("已达到最大拼接高度".to_string())),
                preview,
                auto_finish: true,
            },
            StitchStepResult::Unchanged | StitchStepResult::Backward => WorkerUpdate {
                status: None,
                warning: None,
                preview: None,
                auto_finish,
            },
        };

        post_worker_update(panel_hwnd_raw as HWND, &worker_updates, update);
        if auto_finish {
            break;
        }
    }
}

/// Sleeps up to `duration_ms` in short cancellable slices, returning `false` if `stop_flag` trips.
fn sleep_cancellable_ms(duration_ms: u64, stop_flag: &AtomicBool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(duration_ms);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if stop_flag.load(Ordering::SeqCst) {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
    !stop_flag.load(Ordering::SeqCst)
}

/// Polls until consecutive captured frames settle (`mean_abs_diff < 0.4`) or `STABLE_MAX_POLLS` elapses.
fn wait_for_stable_frame(grabber: &RegionGrabber, stop_flag: &AtomicBool) -> Option<RgbaImage> {
    if stop_flag.load(Ordering::SeqCst) {
        return None;
    }
    let mut prev = grabber.capture().ok()?;
    let mut prev_gray = GrayFrame::from_rgba(&prev, DEFAULT_SAMPLE_WIDTH);

    for _ in 0..STABLE_MAX_POLLS {
        if !sleep_cancellable_ms(STABLE_POLL_INTERVAL_MS, stop_flag) {
            return None;
        }
        let Ok(cur) = grabber.capture() else {
            continue;
        };
        let cur_gray = GrayFrame::from_rgba(&cur, DEFAULT_SAMPLE_WIDTH);
        if let (Some(a), Some(b)) = (&cur_gray, &prev_gray) {
            if a.mean_abs_diff(b) < STABLE_DIFF_THRESHOLD {
                return Some(cur);
            }
        }
        prev = cur;
        prev_gray = cur_gray;
    }
    Some(prev)
}

/// Enqueues `update` into the `Arc<Mutex<VecDeque<WorkerUpdate>>>` queue and posts a leak-free
/// notification (`lparam = 0`). Dropping `panel_hwnd` early can never leak memory.
fn post_worker_update(
    panel_hwnd: HWND,
    queue: &Mutex<VecDeque<WorkerUpdate>>,
    update: WorkerUpdate,
) {
    if let Ok(mut q) = queue.lock() {
        if update.preview.is_some() {
            for pending in q.iter_mut() {
                pending.preview = None;
            }
        }
        q.push_back(update);
    }
    unsafe {
        PostMessageW(panel_hwnd, WM_SCROLL_WORKER_UPDATE, 0, 0);
    }
}

fn create_border_window(selection_px: RectI, scale: f32) -> Result<HWND, PlatformError> {
    let (border_rect, pad) = compute_border_window_rect(selection_px, scale);
    let w_u32 = u32::try_from(border_rect.width).unwrap_or(0);
    let h_u32 = u32::try_from(border_rect.height).unwrap_or(0);

    let mut pixmap = Pixmap::new(w_u32, h_u32)
        .ok_or_else(|| PlatformError::Capture("failed to allocate border pixmap".to_string()))?;
    pixmap.fill(Color::TRANSPARENT);

    // Draw a crisp dashed red rectangle centered inside the padding band OUTSIDE `selection_px`.
    let stroke_w = (2.0 * scale).max(2.0);
    let inset = (pad as f32) * 0.5;
    if let Some(r) = Rect::from_ltrb(
        inset,
        inset,
        (w_u32 as f32 - inset).max(inset + 1.0),
        (h_u32 as f32 - inset).max(inset + 1.0),
    ) {
        let mut pb = PathBuilder::new();
        pb.push_rect(r);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(255, 59, 48, 255);
            paint.anti_alias = true;
            let stroke = Stroke {
                width: stroke_w,
                dash: StrokeDash::new(vec![6.0 * scale, 4.0 * scale], 0.0),
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    let mut surface = DibSurface::new(w_u32, h_u32)
        .ok_or_else(|| PlatformError::Capture("failed to allocate border DIB".to_string()))?;
    surface.copy_from_pixmap(&pixmap);

    let class_name = to_wide_null(BORDER_CLASS_NAME);
    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            ptr::null(),
            WS_POPUP,
            border_rect.x,
            border_rect.y,
            border_rect.width,
            border_rect.height,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(PlatformError::Capture(
            "CreateWindowExW failed for BorderWindow".to_string(),
        ));
    }

    let _ = exclude_window_from_capture(hwnd);
    let _ = surface.update_layered_window(hwnd, border_rect.x, border_rect.y);
    Ok(hwnd)
}

fn register_scroll_classes() -> Result<(), PlatformError> {
    let mut failed = false;
    REGISTER_SCROLL_CLASSES.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let border_cls = to_wide_null(BORDER_CLASS_NAME);
        let wc_border = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(DefWindowProcW),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: border_cls.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        if RegisterClassExW(&wc_border) == 0 {
            failed = true;
            return;
        }

        let panel_cls = to_wide_null(PANEL_CLASS_NAME);
        let wc_panel = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(scroll_panel_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: panel_cls.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        if RegisterClassExW(&wc_panel) == 0 {
            failed = true;
        }
    });

    if failed {
        Err(PlatformError::Capture(
            "RegisterClassExW failed for scroll session windows".to_string(),
        ))
    } else {
        Ok(())
    }
}

fn create_ui_font(dip: f32, scale: f32, weight: i32) -> HFONT {
    let height = -dip_to_px(dip, scale, 10);
    let face = to_wide_null("Segoe UI");
    unsafe {
        CreateFontW(
            height,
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

fn create_static_label(
    parent: HWND,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    font: HFONT,
) -> HWND {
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
            id as windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        if !hwnd.is_null() && !font.is_null() {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        }
        hwnd
    }
}

const fn rgb_colorref(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe extern "system" fn scroll_panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Rc<RefCell<ScrollSessionInner>>;
    if ctx_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let session = Box::from_raw(ctx_ptr);
        if let Ok(mut inner) = session.try_borrow_mut() {
            for f in [inner.font_regular, inner.font_medium, inner.font_small] {
                if !f.is_null() {
                    DeleteObject(f as HGDIOBJ);
                }
            }
            for b in [inner.panel_bg_brush, inner.preview_bg_brush] {
                if !b.is_null() {
                    DeleteObject(b as HGDIOBJ);
                }
            }
            inner.font_regular = ptr::null_mut();
            inner.font_medium = ptr::null_mut();
            inner.font_small = ptr::null_mut();
            inner.panel_bg_brush = ptr::null_mut();
            inner.preview_bg_brush = ptr::null_mut();
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let session = Rc::clone(&*ctx_ptr);

    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                if let Ok(inner) = session.try_borrow() {
                    let mut client: RECT = std::mem::zeroed();
                    windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
                    FillRect(hdc, &client, inner.panel_bg_brush);
                    FillRect(hdc, &inner.layout.preview_rect, inner.preview_bg_brush);

                    // Blit stitched preview thumbnail aligned to the bottom of the preview viewport.
                    if let Some(surf) = &inner.preview_surface {
                        let box_w = inner.layout.preview_w_px as i32;
                        let box_h = inner.layout.preview_h_px as i32;
                        let img_w = surf.width() as i32;
                        let img_h = surf.height() as i32;
                        let draw_w = img_w.min(box_w);
                        let draw_h = img_h.min(box_h);
                        let src_y = (img_h - draw_h).max(0);
                        let dst_x = inner.layout.preview_rect.left + (box_w - draw_w) / 2;
                        let dst_y = inner.layout.preview_rect.bottom - draw_h;
                        surf.blit_subrect_to(
                            hdc,
                            PointI::new(dst_x, dst_y),
                            RectI::new(0, src_y, draw_w, draw_h),
                        );
                    }
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_CTLCOLORSTATIC => {
            if let Ok(inner) = session.try_borrow() {
                let hdc = wparam as HDC;
                let ctrl = lparam as HWND;
                SetBkMode(hdc, TRANSPARENT as i32);
                SetBkColor(hdc, rgb_colorref(248, 248, 250));
                if ctrl == inner.warning_hwnd {
                    SetTextColor(hdc, rgb_colorref(220, 110, 0));
                } else if ctrl == inner.hint_hwnd {
                    SetTextColor(hdc, rgb_colorref(102, 102, 110));
                } else {
                    SetTextColor(hdc, rgb_colorref(28, 28, 32));
                }
                return inner.panel_bg_brush as LRESULT;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER => {
            match wparam {
                TIMER_SETTLE => handle_settle_timer(&session),
                TIMER_MANUAL_POLL => handle_manual_poll_timer(&session),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if code == BN_CLICKED {
                match id {
                    ID_BTN_CANCEL => finish_session(&session, true),
                    ID_BTN_DONE => finish_session(&session, false),
                    _ => {}
                }
            }
            0
        }
        WM_SCROLL_WORKER_UPDATE => {
            let queue = Arc::clone(&session.borrow().worker_updates);
            let drained: Vec<WorkerUpdate> = queue
                .lock()
                .map(|mut q| q.drain(..).collect())
                .unwrap_or_default();
            if !drained.is_empty() {
                let mut latest_status: Option<String> = None;
                let mut latest_warning: Option<Option<String>> = None;
                let mut latest_preview: Option<RgbaImage> = None;
                let mut should_finish = false;
                for update in drained {
                    if let Some(s) = update.status {
                        latest_status = Some(s);
                    }
                    if let Some(w) = update.warning {
                        latest_warning = Some(w);
                    }
                    if let Some(img) = update.preview {
                        latest_preview = Some(img);
                    }
                    if update.auto_finish {
                        should_finish = true;
                    }
                }

                let (status_hwnd, warning_hwnd, finished) = {
                    let mut inner = session.borrow_mut();
                    if inner.finished {
                        (ptr::null_mut(), ptr::null_mut(), true)
                    } else {
                        if let Some(img) = &latest_preview {
                            inner.update_preview_image(img);
                        }
                        (inner.status_hwnd, inner.warning_hwnd, false)
                    }
                };

                if !finished {
                    if let Some(status) = &latest_status {
                        set_label_text_hwnd(status_hwnd, status);
                    }
                    if let Some(warn) = &latest_warning {
                        set_label_text_hwnd(warning_hwnd, warn.as_deref().unwrap_or(""));
                    }
                    if should_finish {
                        finish_session(&session, false);
                    }
                }
            }
            0
        }
        WM_CLOSE => {
            finish_session(&session, true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
