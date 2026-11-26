//! Multi-monitor fullscreen screenshot overlay state machine (selection, window snapping,
//! 8-handle resize with flip-over, magnifier sampling, arrow nudge, locked annotation canvas).

use minishot_core::{ExportAction, PointF, RectF, RectI, RgbaColor, RgbaImage, SizeF};

use crate::canvas_state::CanvasState;
use crate::text::TextRasterizer;
use crate::toolbar::{ToolbarLayout, ToolbarModel};

pub const MAGNIFIER_CELLS: i32 = 15;
pub const MAGNIFIER_ZOOM: f32 = 8.0;
pub const MIN_SCROLL_WIDTH: f32 = 20.0;
pub const MIN_SCROLL_HEIGHT: f32 = 40.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl SelectionHandle {
    pub const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
    ];

    /// Top-left origin coordinates of this handle on `r`.
    pub fn point(self, r: RectF) -> PointF {
        match self {
            Self::TopLeft => PointF::new(r.min_x(), r.min_y()),
            Self::Top => PointF::new(r.mid_x(), r.min_y()),
            Self::TopRight => PointF::new(r.max_x(), r.min_y()),
            Self::Right => PointF::new(r.max_x(), r.mid_y()),
            Self::BottomRight => PointF::new(r.max_x(), r.max_y()),
            Self::Bottom => PointF::new(r.mid_x(), r.max_y()),
            Self::BottomLeft => PointF::new(r.min_x(), r.max_y()),
            Self::Left => PointF::new(r.min_x(), r.mid_y()),
        }
    }

    /// Resizes `original` by dragging this handle to `to` (supports flipping past the opposite edge).
    pub fn resize(self, original: RectF, to: PointF) -> RectF {
        let _ = (original, to);
        todo!("Stage 2 minishot-canvas: implement SelectionHandle::resize")
    }
}

/// Physical monitor geometry and scale factor (`dpi / 96.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorInfo {
    pub id: usize,
    /// Monitor bounds in virtual-desktop physical pixels (top-left origin).
    pub bounds_px: RectI,
    /// Work area (excluding taskbar) in virtual-desktop physical pixels.
    pub work_area_px: RectI,
    /// Display scale factor (`monitor_dpi / 96.0`, e.g., `1.0`, `1.25`, `1.5`, `2.0`).
    pub scale: f32,
}

impl MonitorInfo {
    pub fn logical_size(&self) -> SizeF {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        SizeF::new(
            self.bounds_px.width as f32 / s,
            self.bounds_px.height as f32 / s,
        )
    }

    pub fn logical_bounds(&self) -> RectF {
        let sz = self.logical_size();
        RectF::new(0.0, 0.0, sz.width, sz.height)
    }
}

#[derive(Debug, Clone)]
pub struct FrozenMonitor {
    pub info: MonitorInfo,
    pub image: RgbaImage,
}

/// Visible window rectangle in virtual-desktop physical pixels (top-left origin), front-to-back Z-order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    pub bounds_px: RectI,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    Normal,
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverlayPhase {
    Idle,
    Creating {
        start: PointF,
    },
    Selected,
    Moving {
        start: PointF,
        original: RectF,
    },
    Resizing {
        handle: SelectionHandle,
        original: RectF,
    },
    /// An annotation tool has been activated; selection bounds are locked.
    Locked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagnifierSample {
    /// Physical pixel coordinate within the monitor's frozen image.
    pub pixel_x: i32,
    pub pixel_y: i32,
    pub color: RgbaColor,
    pub hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayCursor {
    Crosshair,
    Arrow,
    OpenHand,
    ClosedHand,
    IBeam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKey {
    Escape,
    Enter,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Char(char),
}

#[derive(Debug, Clone)]
pub enum OverlayOutcome {
    Cancel,
    Image {
        image: RgbaImage,
        scale: f32,
        action: ExportAction,
    },
    Scroll {
        monitor_index: usize,
        /// Selection in monitor-local logical DIPs.
        selection_local: RectF,
        /// Selection in virtual-desktop physical pixels.
        selection_px: RectI,
    },
}

/// Side effect returned by `OverlayState` input handlers to the Win32 host window.
#[derive(Debug, Clone)]
pub enum OverlayCommand {
    None,
    Redraw,
    CopyHex(String),
    Beep,
    Finished(OverlayOutcome),
}

pub struct OverlayState {
    mode: OverlayMode,
    monitors: Vec<FrozenMonitor>,
    windows: Vec<WindowRect>,
    phase: OverlayPhase,
    active_monitor: Option<usize>,
    /// Selection rectangle in `active_monitor`'s local logical DIPs.
    selection: Option<RectF>,
    /// Hovered window rectangle `(monitor_index, local_logical_rect)` while in `Idle`.
    hover: Option<(usize, RectF)>,
    /// Last cursor position `(monitor_index, local_logical_point)`.
    mouse: Option<(usize, PointF)>,
    magnifier: Option<MagnifierSample>,
    toolbar_model: ToolbarModel,
    toolbar_layout: Option<ToolbarLayout>,
    toolbar_visible: bool,
    canvas: Option<CanvasState>,
}

impl OverlayState {
    pub fn new(
        mode: OverlayMode,
        monitors: Vec<FrozenMonitor>,
        windows: Vec<WindowRect>,
    ) -> Self {
        let variant = match mode {
            OverlayMode::Normal => crate::toolbar::ToolbarVariant::Editor { long_capture: true },
            OverlayMode::Scroll => crate::toolbar::ToolbarVariant::ScrollStart,
        };
        Self {
            mode,
            monitors,
            windows,
            phase: OverlayPhase::Idle,
            active_monitor: None,
            selection: None,
            hover: None,
            mouse: None,
            magnifier: None,
            toolbar_model: ToolbarModel::new(variant),
            toolbar_layout: None,
            toolbar_visible: false,
            canvas: None,
        }
    }

    pub const fn mode(&self) -> OverlayMode {
        self.mode
    }

    pub fn monitors(&self) -> &[FrozenMonitor] {
        &self.monitors
    }

    pub fn windows(&self) -> &[WindowRect] {
        &self.windows
    }

    pub const fn phase(&self) -> OverlayPhase {
        self.phase
    }

    pub const fn active_monitor(&self) -> Option<usize> {
        self.active_monitor
    }

    pub const fn selection(&self) -> Option<RectF> {
        self.selection
    }

    pub const fn hover(&self) -> Option<(usize, RectF)> {
        self.hover
    }

    pub const fn mouse(&self) -> Option<(usize, PointF)> {
        self.mouse
    }

    pub fn magnifier(&self) -> Option<&MagnifierSample> {
        self.magnifier.as_ref()
    }

    pub fn toolbar_model(&self) -> &ToolbarModel {
        &self.toolbar_model
    }

    pub fn toolbar_layout(&self) -> Option<&ToolbarLayout> {
        if self.toolbar_visible {
            self.toolbar_layout.as_ref()
        } else {
            None
        }
    }

    pub fn canvas(&self) -> Option<&CanvasState> {
        self.canvas.as_ref()
    }

    pub fn canvas_mut(&mut self) -> Option<&mut CanvasState> {
        self.canvas.as_mut()
    }

    pub fn is_editing_text(&self) -> bool {
        self.canvas
            .as_ref()
            .is_some_and(CanvasState::is_editing_text)
    }

    pub const fn shows_handles(&self) -> bool {
        matches!(
            self.phase,
            OverlayPhase::Selected | OverlayPhase::Moving { .. } | OverlayPhase::Resizing { .. }
        )
    }

    pub const fn shows_magnifier(&self) -> bool {
        matches!(
            self.phase,
            OverlayPhase::Idle | OverlayPhase::Creating { .. } | OverlayPhase::Resizing { .. }
        )
    }

    pub fn cursor_for(&self, monitor_index: usize, local_pt: PointF) -> OverlayCursor {
        let _ = (monitor_index, local_pt);
        todo!("Stage 2 minishot-canvas: implement OverlayState::cursor_for")
    }

    pub fn mouse_move(&mut self, monitor_index: usize, local_pt: PointF) -> OverlayCommand {
        let _ = (monitor_index, local_pt);
        todo!("Stage 2 minishot-canvas: implement OverlayState::mouse_move")
    }

    pub fn mouse_down(
        &mut self,
        monitor_index: usize,
        local_pt: PointF,
        click_count: u32,
        text: &dyn TextRasterizer,
    ) -> OverlayCommand {
        let _ = (monitor_index, local_pt, click_count, text);
        todo!("Stage 2 minishot-canvas: implement OverlayState::mouse_down")
    }

    pub fn mouse_drag(
        &mut self,
        monitor_index: usize,
        local_pt: PointF,
        shift: bool,
    ) -> OverlayCommand {
        let _ = (monitor_index, local_pt, shift);
        todo!("Stage 2 minishot-canvas: implement OverlayState::mouse_drag")
    }

    pub fn mouse_up(&mut self, monitor_index: usize, local_pt: PointF) -> OverlayCommand {
        let _ = (monitor_index, local_pt);
        todo!("Stage 2 minishot-canvas: implement OverlayState::mouse_up")
    }

    pub fn right_click(&mut self, monitor_index: usize, local_pt: PointF) -> OverlayCommand {
        let _ = (monitor_index, local_pt);
        todo!("Stage 2 minishot-canvas: implement OverlayState::right_click")
    }

    pub fn key_down(
        &mut self,
        key: OverlayKey,
        ctrl: bool,
        shift: bool,
        text: &dyn TextRasterizer,
    ) -> OverlayCommand {
        let _ = (key, ctrl, shift, text);
        todo!("Stage 2 minishot-canvas: implement OverlayState::key_down")
    }

    /// Crops `selection` from `monitor_index`'s frozen image, returning `(cropped_image, snapped_local_rect)`.
    pub fn crop_selection(&self, monitor_index: usize, selection: RectF) -> Option<(RgbaImage, RectF)> {
        let _ = (monitor_index, selection);
        todo!("Stage 2 minishot-canvas: implement OverlayState::crop_selection")
    }
}
