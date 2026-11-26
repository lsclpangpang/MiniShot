//! Reusable native Win32 borderless multiline `EDIT` control for inline text annotations,
//! providing native Windows IME composition (Chinese/CJK) in both the fullscreen overlay
//! and the standalone long-screenshot editor window.

use std::ptr;

use minishot_canvas::{AnnotationColor, SizeLevel, TextEditState, TEXT_SIZES};
use minishot_core::{PointF, RectF};
use minishot_win_platform::to_wide_null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetStockObject, InvalidateRect, MapWindowPoints, SetBkMode,
    SetTextColor, ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    FF_SWISS, FW_BOLD, HDC, HFONT, HGDIOBJ, NULL_BRUSH, OUT_TT_PRECIS, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::EM_SETSEL;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetActiveWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DestroyWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, MoveWindow, PostMessageW, SendMessageW,
    SetWindowLongPtrW, SetWindowTextW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
    GWLP_USERDATA, GWLP_WNDPROC, WM_APP, WM_CHAR, WM_KEYDOWN, WM_NCDESTROY, WM_SETFONT, WNDPROC,
    WS_CHILD, WS_VISIBLE,
};

use crate::common::{crlf_to_lf, lf_to_crlf};

/// Posted by the subclassed `EDIT` control to its parent when the user commits (`Esc` or `Ctrl+Enter`).
pub const WM_INLINE_EDIT_COMMIT: u32 = WM_APP + 40;
/// Posted to request the parent repaint the background behind the transparent `EDIT` control.
pub const WM_INLINE_EDIT_REPAINT_BG: u32 = WM_APP + 41;

const WM_IME_COMPOSITION: u32 = 0x010F;
const WM_IME_ENDCOMPOSITION: u32 = 0x010E;

struct EditSubclassData {
    orig_proc: WNDPROC,
    parent_hwnd: HWND,
}

pub struct InlineTextEditor {
    parent_hwnd: HWND,
    hwnd: HWND,
    font: HFONT,
    color: AnnotationColor,
    size: SizeLevel,
    scale: f32,
    last_rect_px: RECT,
    suppress_change: bool,
}

impl InlineTextEditor {
    /// Creates and focuses a borderless multiline `EDIT` child inside `parent_hwnd`.
    pub fn create(
        parent_hwnd: HWND,
        edit: &TextEditState,
        rect_logical: RectF,
        origin_offset_px: PointF,
        scale: f32,
    ) -> Option<Self> {
        let s = if scale > 0.0 { scale } else { 1.0 };
        let rect_px = logical_to_parent_rect(rect_logical, origin_offset_px, s);
        let class = to_wide_null("EDIT");
        let initial_text = to_wide_null(&lf_to_crlf(&edit.text));

        unsafe {
            let hinstance = GetModuleHandleW(ptr::null());
            let style = WS_CHILD
                | WS_VISIBLE
                | ES_MULTILINE as u32
                | ES_AUTOVSCROLL as u32
                | ES_AUTOHSCROLL as u32
                | ES_WANTRETURN as u32;
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                initial_text.as_ptr(),
                style,
                rect_px.left,
                rect_px.top,
                (rect_px.right - rect_px.left).max(40),
                (rect_px.bottom - rect_px.top).max(20),
                parent_hwnd,
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }

            let font = create_annotation_font(edit.size, s);
            if !font.is_null() {
                SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
            }

            // Subclass the EDIT control to handle Esc / Ctrl+Enter commit and IME repainting.
            let prev = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
            let orig_proc: WNDPROC = if prev != 0 {
                Some(std::mem::transmute::<
                    isize,
                    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                >(prev))
            } else {
                None
            };
            let data = Box::new(EditSubclassData {
                orig_proc,
                parent_hwnd,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(data) as isize);
            SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as usize as isize,
            );

            // Place caret at the end of existing text and focus so IME attaches immediately.
            let char_len = GetWindowTextLengthW(hwnd) as isize;
            SendMessageW(hwnd, EM_SETSEL, char_len as WPARAM, char_len);
            SetFocus(hwnd);

            Some(Self {
                parent_hwnd,
                hwnd,
                font,
                color: edit.color,
                size: edit.size,
                scale: s,
                last_rect_px: rect_px,
                suppress_change: false,
            })
        }
    }

    pub const fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub const fn parent_hwnd(&self) -> HWND {
        self.parent_hwnd
    }

    pub const fn is_suppressing_change(&self) -> bool {
        self.suppress_change
    }

    /// Reads the current text from the Win32 `EDIT` box normalized to `\n` line endings.
    pub fn read_text(&self) -> String {
        unsafe {
            let len = GetWindowTextLengthW(self.hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = GetWindowTextW(self.hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied <= 0 {
                return String::new();
            }
            let raw = String::from_utf16_lossy(&buf[..copied as usize]);
            crlf_to_lf(&raw)
        }
    }

    /// Updates font/color/geometry if the active `TextEditState` or viewport offset changed.
    pub fn sync(
        &mut self,
        edit: &TextEditState,
        rect_logical: RectF,
        origin_offset_px: PointF,
        scale: f32,
        sync_text_from_state: bool,
    ) {
        let s = if scale > 0.0 { scale } else { 1.0 };
        let style_changed = self.size != edit.size || (self.scale - s).abs() > 0.001;
        let color_changed = self.color != edit.color;
        self.color = edit.color;

        if style_changed {
            self.size = edit.size;
            self.scale = s;
            let new_font = create_annotation_font(edit.size, s);
            if !new_font.is_null() {
                unsafe {
                    SendMessageW(self.hwnd, WM_SETFONT, new_font as WPARAM, 1);
                    if !self.font.is_null() {
                        DeleteObject(self.font as HGDIOBJ);
                    }
                }
                self.font = new_font;
            }
        }

        if sync_text_from_state {
            let current = self.read_text();
            if current != edit.text {
                self.suppress_change = true;
                let wide = to_wide_null(&lf_to_crlf(&edit.text));
                unsafe {
                    SetWindowTextW(self.hwnd, wide.as_ptr());
                }
                self.suppress_change = false;
            }
        }

        let rect_px = logical_to_parent_rect(rect_logical, origin_offset_px, s);
        if rect_px.left != self.last_rect_px.left
            || rect_px.top != self.last_rect_px.top
            || rect_px.right != self.last_rect_px.right
            || rect_px.bottom != self.last_rect_px.bottom
        {
            let old = self.last_rect_px;
            self.last_rect_px = rect_px;
            unsafe {
                MoveWindow(
                    self.hwnd,
                    rect_px.left,
                    rect_px.top,
                    (rect_px.right - rect_px.left).max(40),
                    (rect_px.bottom - rect_px.top).max(20),
                    1,
                );
                // Repaint union of old and new area on parent so dashed outline and transparent
                // background never leave stale pixels behind.
                let union = RECT {
                    left: old.left.min(rect_px.left) - 8,
                    top: old.top.min(rect_px.top) - 8,
                    right: old.right.max(rect_px.right) + 8,
                    bottom: old.bottom.max(rect_px.bottom) + 8,
                };
                InvalidateRect(self.parent_hwnd, &union, 0);
            }
        } else if color_changed || style_changed {
            self.invalidate_backdrop();
        }

        // Keep keyboard/IME focus inside the active inline edit box if a toolbar style click
        // temporarily focused the parent host window.
        unsafe {
            if GetActiveWindow() == self.parent_hwnd && GetFocus() != self.hwnd {
                SetFocus(self.hwnd);
            }
        }
    }

    /// Invalidates the parent region beneath the `EDIT` control so transparent text never smears.
    pub fn invalidate_backdrop(&self) {
        unsafe {
            let expanded = RECT {
                left: self.last_rect_px.left - 8,
                top: self.last_rect_px.top - 8,
                right: self.last_rect_px.right + 8,
                bottom: self.last_rect_px.bottom + 8,
            };
            InvalidateRect(self.parent_hwnd, &expanded, 0);
            InvalidateRect(self.hwnd, ptr::null(), 0);
        }
    }

    /// Handles parent `WM_CTLCOLOREDIT` so the inline `EDIT` renders in the active annotation color
    /// with a transparent background over the frozen screenshot/canvas.
    #[allow(dead_code)]
    pub fn handle_ctlcolor(&self, hdc: HDC) -> LRESULT {
        apply_ctlcolor(hdc, self.color)
    }

    /// Destroys the child `EDIT` window and returns focus to its parent.
    pub fn destroy(mut self) {
        self.destroy_inner();
    }

    fn destroy_inner(&mut self) {
        if !self.hwnd.is_null() {
            let parent = self.parent_hwnd;
            let rect = self.last_rect_px;
            unsafe {
                DestroyWindow(self.hwnd);
                if !parent.is_null() {
                    let expanded = RECT {
                        left: rect.left - 8,
                        top: rect.top - 8,
                        right: rect.right + 8,
                        bottom: rect.bottom + 8,
                    };
                    InvalidateRect(parent, &expanded, 0);
                    SetFocus(parent);
                }
            }
            self.hwnd = ptr::null_mut();
        }
        if !self.font.is_null() {
            unsafe {
                DeleteObject(self.font as HGDIOBJ);
            }
            self.font = ptr::null_mut();
        }
    }
}

impl Drop for InlineTextEditor {
    fn drop(&mut self) {
        self.destroy_inner();
    }
}

fn logical_to_parent_rect(rect_logical: RectF, origin_offset_px: PointF, scale: f32) -> RECT {
    let left = (origin_offset_px.x + rect_logical.x * scale).round() as i32;
    let top = (origin_offset_px.y + rect_logical.y * scale).round() as i32;
    let width = (rect_logical.width * scale).ceil().max(40.0 * scale) as i32;
    let height = (rect_logical.height * scale).ceil().max(24.0 * scale) as i32;
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// Applies transparent background + annotation foreground color in `WM_CTLCOLOREDIT`
/// without requiring any `RefCell` borrow on parent window state.
pub fn apply_ctlcolor(hdc: HDC, color: AnnotationColor) -> LRESULT {
    unsafe {
        let colorref = (color.r as u32) | ((color.g as u32) << 8) | ((color.b as u32) << 16);
        SetTextColor(hdc, colorref);
        SetBkMode(hdc, TRANSPARENT as i32);
        GetStockObject(NULL_BRUSH) as LRESULT
    }
}

fn create_annotation_font(size: SizeLevel, scale: f32) -> HFONT {
    // Match `GdiTextRasterizer` (`Segoe UI`, `FW_BOLD`, `ANTIALIASED_QUALITY`) so live inline
    // editing metrics and appearance stay aligned with committed rasterized text annotations.
    let px_height = -((TEXT_SIZES[size.index()] * scale).round().max(1.0) as i32);
    let face = to_wide_null("Segoe UI");
    unsafe {
        CreateFontW(
            px_height,
            0,
            0,
            0,
            FW_BOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_SWISS) as u32,
            face.as_ptr(),
        )
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditSubclassData;
    if ptr.is_null() {
        return 0;
    }
    let orig_proc = (*ptr).orig_proc;
    let parent_hwnd = (*ptr).parent_hwnd;

    match msg {
        WM_KEYDOWN => {
            let vk = wparam as u16;
            if vk == VK_ESCAPE {
                PostMessageW(parent_hwnd, WM_INLINE_EDIT_COMMIT, 0, 0);
                return 0;
            }
            if vk == VK_RETURN && (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 {
                PostMessageW(parent_hwnd, WM_INLINE_EDIT_COMMIT, 0, 0);
                return 0;
            }
            // Request parent background refresh after edits like Backspace/Delete.
            PostMessageW(parent_hwnd, WM_INLINE_EDIT_REPAINT_BG, 0, 0);
        }
        WM_CHAR => {
            // Suppress beep for Escape (0x1B) and Ctrl+Enter (0x0A).
            if wparam == 0x1B || wparam == 0x0A {
                return 0;
            }
            PostMessageW(parent_hwnd, WM_INLINE_EDIT_REPAINT_BG, 0, 0);
        }
        WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
            let res = CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam);
            // Refresh parent backdrop around the edit box during live CJK IME composition.
            let mut wr: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut wr) != 0 {
                MapWindowPoints(
                    ptr::null_mut(),
                    parent_hwnd,
                    &mut wr as *mut RECT as *mut _,
                    2,
                );
                let expanded = RECT {
                    left: wr.left - 8,
                    top: wr.top - 8,
                    right: wr.right + 8,
                    bottom: wr.bottom + 8,
                };
                InvalidateRect(parent_hwnd, &expanded, 0);
            }
            return res;
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let res = CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam);
            drop(Box::from_raw(ptr));
            return res;
        }
        _ => {}
    }

    CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam)
}
