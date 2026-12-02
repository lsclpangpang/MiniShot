//! Multi-monitor fullscreen screenshot overlay state machine (selection, window snapping,
//! 8-handle resize with flip-over, magnifier sampling, arrow nudge, locked annotation canvas).

use minishot_core::{ExportAction, PointF, PointI, RectF, RectI, RgbaColor, RgbaImage, SizeF};

use crate::canvas_state::CanvasState;
use crate::model::{CanvasContent, Tool};
use crate::text::TextRasterizer;
use crate::toolbar::{ToolbarAction, ToolbarEvent, ToolbarLayout, ToolbarModel, ToolbarVariant};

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
        let mut min_x = original.min_x();
        let mut max_x = original.max_x();
        let mut min_y = original.min_y();
        let mut max_y = original.max_y();

        match self {
            Self::TopLeft | Self::Left | Self::BottomLeft => min_x = to.x,
            Self::TopRight | Self::Right | Self::BottomRight => max_x = to.x,
            Self::Top | Self::Bottom => {}
        }
        match self {
            Self::TopLeft | Self::Top | Self::TopRight => min_y = to.y,
            Self::BottomLeft | Self::Bottom | Self::BottomRight => max_y = to.y,
            Self::Left | Self::Right => {}
        }

        RectF::new(
            min_x.min(max_x),
            min_y.min(max_y),
            (max_x - min_x).abs(),
            (max_y - min_y).abs(),
        )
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

    /// Monitor work area (excluding taskbar) in monitor-local logical DIP coordinates.
    pub fn logical_work_area(&self) -> RectF {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        if let Some(wa) = self.work_area_px.intersect(self.bounds_px) {
            RectF::new(
                (wa.x - self.bounds_px.x) as f32 / s,
                (wa.y - self.bounds_px.y) as f32 / s,
                wa.width as f32 / s,
                wa.height as f32 / s,
            )
        } else {
            self.logical_bounds()
        }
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
    pub fn new(mode: OverlayMode, monitors: Vec<FrozenMonitor>, windows: Vec<WindowRect>) -> Self {
        let variant = match mode {
            OverlayMode::Normal => ToolbarVariant::Editor { long_capture: true },
            OverlayMode::Scroll => ToolbarVariant::ScrollStart,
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
        if self.active_monitor == Some(monitor_index) {
            if let Some(layout) = self.toolbar_layout() {
                if layout.bounds().contains(local_pt) {
                    return OverlayCursor::Arrow;
                }
            }
        }
        match self.phase {
            OverlayPhase::Selected => {
                if self.active_monitor == Some(monitor_index) {
                    if let Some(sel) = self.selection {
                        let on_handle = SelectionHandle::ALL
                            .iter()
                            .any(|h| h.point(sel).distance_to(local_pt) <= 8.0);
                        if on_handle {
                            return OverlayCursor::Crosshair;
                        }
                        if sel.contains(local_pt) {
                            return OverlayCursor::OpenHand;
                        }
                    }
                }
                OverlayCursor::Crosshair
            }
            OverlayPhase::Moving { .. } => OverlayCursor::ClosedHand,
            OverlayPhase::Locked => {
                if self.active_monitor == Some(monitor_index) {
                    if let Some(sel) = self.selection {
                        if sel.contains(local_pt)
                            && self.canvas.as_ref().and_then(CanvasState::tool) == Some(Tool::Text)
                        {
                            return OverlayCursor::IBeam;
                        }
                    }
                }
                OverlayCursor::Crosshair
            }
            OverlayPhase::Idle | OverlayPhase::Creating { .. } | OverlayPhase::Resizing { .. } => {
                OverlayCursor::Crosshair
            }
        }
    }

    pub fn mouse_move(&mut self, monitor_index: usize, local_pt: PointF) -> OverlayCommand {
        if monitor_index >= self.monitors.len() {
            return OverlayCommand::None;
        }
        self.mouse = Some((monitor_index, local_pt));
        if matches!(self.phase, OverlayPhase::Idle) {
            self.update_magnifier();
            self.hover = self
                .window_rect_at(monitor_index, local_pt)
                .map(|r| (monitor_index, r));
            OverlayCommand::Redraw
        } else if self.shows_magnifier() {
            self.update_magnifier();
            OverlayCommand::Redraw
        } else {
            // In Selected or Locked (non-dragging), nothing visual depends on cursor position.
            OverlayCommand::None
        }
    }

    pub fn mouse_down(
        &mut self,
        monitor_index: usize,
        local_pt: PointF,
        click_count: u32,
        text: &dyn TextRasterizer,
    ) -> OverlayCommand {
        if monitor_index >= self.monitors.len() {
            return OverlayCommand::None;
        }
        self.mouse = Some((monitor_index, local_pt));
        self.update_magnifier();

        // 1. Check floating toolbar clicks first.
        if self.toolbar_visible && self.active_monitor == Some(monitor_index) {
            if let Some(layout) = self.toolbar_layout.clone() {
                if layout.bounds().contains(local_pt) {
                    if let Some(item) = layout.hit_test(local_pt) {
                        return self.handle_toolbar_click(item.kind, text);
                    }
                    return OverlayCommand::None;
                }
            }
        }

        // 2. If locked, route interaction to the annotation canvas.
        if matches!(self.phase, OverlayPhase::Locked) {
            if self.active_monitor == Some(monitor_index) {
                if let (Some(sel), Some(canvas)) = (self.selection, self.canvas.as_mut()) {
                    let cp = PointF::new(local_pt.x - sel.x, local_pt.y - sel.y);
                    if click_count >= 2
                        && sel.contains(local_pt)
                        && canvas.try_double_click_confirm(cp, text)
                    {
                        return if self.mode == OverlayMode::Scroll {
                            self.start_scroll()
                        } else {
                            self.confirm(ExportAction::Done, text)
                        };
                    }
                    if canvas.is_editing_text() || sel.contains(local_pt) {
                        if canvas.mouse_down(cp, click_count, text) {
                            return OverlayCommand::Redraw;
                        }
                    } else if canvas.deselect() {
                        return OverlayCommand::Redraw;
                    }
                }
            }
            return OverlayCommand::None;
        }

        // 3. Selection state machine.
        match self.phase {
            OverlayPhase::Idle => {
                self.begin_create(monitor_index, local_pt);
                OverlayCommand::Redraw
            }
            OverlayPhase::Selected => {
                let Some(sel) = self.selection else {
                    self.begin_create(monitor_index, local_pt);
                    return OverlayCommand::Redraw;
                };
                if self.active_monitor != Some(monitor_index) {
                    self.begin_create(monitor_index, local_pt);
                    return OverlayCommand::Redraw;
                }

                if click_count >= 2 && sel.contains(local_pt) {
                    return if self.mode == OverlayMode::Scroll {
                        self.start_scroll()
                    } else {
                        self.confirm(ExportAction::Done, text)
                    };
                }

                if let Some(handle) = SelectionHandle::ALL
                    .into_iter()
                    .find(|h| h.point(sel).distance_to(local_pt) <= 8.0)
                {
                    self.phase = OverlayPhase::Resizing {
                        handle,
                        original: sel,
                    };
                    self.toolbar_visible = false;
                } else if sel.contains(local_pt) {
                    self.phase = OverlayPhase::Moving {
                        start: local_pt,
                        original: sel,
                    };
                    self.toolbar_visible = false;
                } else {
                    self.begin_create(monitor_index, local_pt);
                }
                OverlayCommand::Redraw
            }
            OverlayPhase::Creating { .. }
            | OverlayPhase::Moving { .. }
            | OverlayPhase::Resizing { .. }
            | OverlayPhase::Locked => OverlayCommand::None,
        }
    }

    pub fn mouse_drag(
        &mut self,
        monitor_index: usize,
        local_pt: PointF,
        shift: bool,
    ) -> OverlayCommand {
        if monitor_index >= self.monitors.len() {
            return OverlayCommand::None;
        }

        if matches!(self.phase, OverlayPhase::Locked) {
            if self.active_monitor == Some(monitor_index) {
                if let (Some(sel), Some(canvas)) = (self.selection, self.canvas.as_mut()) {
                    let cp = PointF::new(local_pt.x - sel.x, local_pt.y - sel.y);
                    self.mouse = Some((monitor_index, local_pt));
                    if canvas.mouse_move(cp, shift) {
                        return OverlayCommand::Redraw;
                    }
                }
            }
            return OverlayCommand::None;
        }

        if self.active_monitor != Some(monitor_index) {
            return OverlayCommand::None;
        }

        let b = self.monitors[monitor_index].info.logical_bounds();
        let p = PointF::new(
            local_pt.x.clamp(b.min_x(), b.max_x()),
            local_pt.y.clamp(b.min_y(), b.max_y()),
        );

        let prev_sel = self.selection;
        let prev_mag = self
            .magnifier
            .as_ref()
            .map(|m| (m.pixel_x, m.pixel_y, m.color));

        match self.phase {
            OverlayPhase::Creating { start } => {
                self.selection = Some(RectF::from_points(start, p).rounded());
            }
            OverlayPhase::Moving { start, original } => {
                let mut r = original.offset(p.x - start.x, p.y - start.y);
                let max_x = (b.max_x() - r.width).max(b.min_x());
                let max_y = (b.max_y() - r.height).max(b.min_y());
                r.x = r.x.clamp(b.min_x(), max_x);
                r.y = r.y.clamp(b.min_y(), max_y);
                self.selection = Some(r.rounded());
            }
            OverlayPhase::Resizing { handle, original } => {
                self.selection = Some(handle.resize(original, p).rounded());
            }
            OverlayPhase::Idle | OverlayPhase::Selected | OverlayPhase::Locked => {
                return OverlayCommand::None;
            }
        }

        self.mouse = Some((monitor_index, p));
        if self.shows_magnifier() {
            self.update_magnifier();
        }
        let next_mag = self
            .magnifier
            .as_ref()
            .map(|m| (m.pixel_x, m.pixel_y, m.color));
        if self.selection == prev_sel && (!self.shows_magnifier() || next_mag == prev_mag) {
            return OverlayCommand::None;
        }
        OverlayCommand::Redraw
    }

    pub fn mouse_up(&mut self, monitor_index: usize, local_pt: PointF) -> OverlayCommand {
        if monitor_index >= self.monitors.len() {
            return OverlayCommand::None;
        }

        if matches!(self.phase, OverlayPhase::Locked) {
            if self.active_monitor == Some(monitor_index) {
                if let (Some(sel), Some(canvas)) = (self.selection, self.canvas.as_mut()) {
                    let cp = PointF::new(local_pt.x - sel.x, local_pt.y - sel.y);
                    if canvas.mouse_up(cp) {
                        return OverlayCommand::Redraw;
                    }
                }
            }
            return OverlayCommand::None;
        }

        match self.phase {
            OverlayPhase::Creating { .. } => {
                let target_idx = self.active_monitor.unwrap_or(monitor_index);
                let is_click = self
                    .selection
                    .is_none_or(|s| s.width < 4.0 && s.height < 4.0);
                if is_click {
                    self.selection = Some(
                        self.window_rect_at(target_idx, local_pt)
                            .unwrap_or_else(|| self.monitors[target_idx].info.logical_bounds()),
                    );
                }
                self.phase = OverlayPhase::Selected;
                self.hover = None;
                self.show_toolbar();
                OverlayCommand::Redraw
            }
            OverlayPhase::Moving { .. } | OverlayPhase::Resizing { .. } => {
                let target_idx = self.active_monitor.unwrap_or(monitor_index);
                if let Some(sel) = self.selection {
                    if sel.width < 2.0 || sel.height < 2.0 {
                        let b = self.monitors[target_idx].info.logical_bounds();
                        let expanded = sel.inset(-1.0, -1.0);
                        self.selection = expanded.intersect(b).or(Some(expanded));
                    }
                }
                self.phase = OverlayPhase::Selected;
                self.hover = None;
                self.show_toolbar();
                OverlayCommand::Redraw
            }
            OverlayPhase::Idle | OverlayPhase::Selected | OverlayPhase::Locked => {
                OverlayCommand::None
            }
        }
    }

    pub fn right_click(&mut self, monitor_index: usize, local_pt: PointF) -> OverlayCommand {
        if monitor_index >= self.monitors.len() {
            return OverlayCommand::None;
        }
        match self.phase {
            OverlayPhase::Selected => {
                self.phase = OverlayPhase::Idle;
                self.selection = None;
                self.active_monitor = None;
                self.toolbar_visible = false;
                self.toolbar_layout = None;
                self.mouse = Some((monitor_index, local_pt));
                self.update_magnifier();
                self.hover = self
                    .window_rect_at(monitor_index, local_pt)
                    .map(|r| (monitor_index, r));
                OverlayCommand::Redraw
            }
            OverlayPhase::Locked => OverlayCommand::None,
            OverlayPhase::Idle
            | OverlayPhase::Creating { .. }
            | OverlayPhase::Moving { .. }
            | OverlayPhase::Resizing { .. } => OverlayCommand::Finished(OverlayOutcome::Cancel),
        }
    }

    pub fn key_down(
        &mut self,
        key: OverlayKey,
        ctrl: bool,
        shift: bool,
        text: &dyn TextRasterizer,
    ) -> OverlayCommand {
        if ctrl && !shift {
            match key {
                OverlayKey::Char('c' | 'C') => {
                    if self.selection.is_some() && self.mode == OverlayMode::Normal {
                        return self.confirm(ExportAction::Copy, text);
                    }
                    return OverlayCommand::None;
                }
                OverlayKey::Char('s' | 'S') => {
                    if self.selection.is_some() && self.mode == OverlayMode::Normal {
                        return self.confirm(ExportAction::Save, text);
                    }
                    return OverlayCommand::None;
                }
                OverlayKey::Char('z' | 'Z') => {
                    if self.canvas.as_mut().is_some_and(CanvasState::undo) {
                        return OverlayCommand::Redraw;
                    }
                    return OverlayCommand::None;
                }
                OverlayKey::Char('y' | 'Y') => {
                    if self.canvas.as_mut().is_some_and(CanvasState::redo) {
                        return OverlayCommand::Redraw;
                    }
                    return OverlayCommand::None;
                }
                _ => {}
            }
        }

        if ctrl && shift {
            if let OverlayKey::Char('z' | 'Z') = key {
                if self.canvas.as_mut().is_some_and(CanvasState::redo) {
                    return OverlayCommand::Redraw;
                }
                return OverlayCommand::None;
            }
        }

        match key {
            OverlayKey::Escape => {
                if let Some(canvas) = self.canvas.as_mut() {
                    if canvas.is_editing_text() {
                        canvas.commit_text();
                        return OverlayCommand::Redraw;
                    }
                    if canvas.deselect() {
                        return OverlayCommand::Redraw;
                    }
                }
                OverlayCommand::Finished(OverlayOutcome::Cancel)
            }
            OverlayKey::Enter => {
                if self.selection.is_some() {
                    if self.mode == OverlayMode::Scroll {
                        self.start_scroll()
                    } else {
                        self.confirm(ExportAction::Done, text)
                    }
                } else {
                    OverlayCommand::None
                }
            }
            OverlayKey::Delete => {
                if self
                    .canvas
                    .as_mut()
                    .is_some_and(CanvasState::delete_selected)
                {
                    OverlayCommand::Redraw
                } else {
                    OverlayCommand::None
                }
            }
            OverlayKey::Left | OverlayKey::Right | OverlayKey::Up | OverlayKey::Down => {
                let step = if shift { 10.0 } else { 1.0 };
                let (dx, dy) = match key {
                    OverlayKey::Left => (-step, 0.0),
                    OverlayKey::Right => (step, 0.0),
                    OverlayKey::Up => (0.0, -step),
                    OverlayKey::Down => (0.0, step),
                    _ => (0.0, 0.0),
                };
                if matches!(self.phase, OverlayPhase::Selected) {
                    if let (Some(sel), Some(idx)) = (self.selection, self.active_monitor) {
                        let b = self.monitors[idx].info.logical_bounds();
                        let mut r = sel.offset(dx, dy);
                        let max_x = (b.max_x() - r.width).max(b.min_x());
                        let max_y = (b.max_y() - r.height).max(b.min_y());
                        r.x = r.x.clamp(b.min_x(), max_x);
                        r.y = r.y.clamp(b.min_y(), max_y);
                        self.selection = Some(r);
                        self.reposition_toolbar();
                        return OverlayCommand::Redraw;
                    }
                } else if matches!(self.phase, OverlayPhase::Locked)
                    && self
                        .canvas
                        .as_mut()
                        .is_some_and(|c| c.nudge_selected(dx, dy))
                {
                    return OverlayCommand::Redraw;
                }
                OverlayCommand::None
            }
            OverlayKey::Char('c' | 'C') if !ctrl => {
                if self.shows_magnifier() {
                    if let Some(mag) = &self.magnifier {
                        return OverlayCommand::CopyHex(mag.hex.clone());
                    }
                }
                OverlayCommand::None
            }
            OverlayKey::Char('s' | 'S') if !ctrl && !shift => {
                if !self.is_editing_text()
                    && matches!(self.phase, OverlayPhase::Selected | OverlayPhase::Locked)
                {
                    return self.start_scroll();
                }
                OverlayCommand::None
            }
            OverlayKey::Char(_) => OverlayCommand::None,
        }
    }

    /// Crops `selection` from `monitor_index`'s frozen image, returning `(cropped_image, snapped_local_rect)`.
    pub fn crop_selection(
        &self,
        monitor_index: usize,
        selection: RectF,
    ) -> Option<(RgbaImage, RectF)> {
        let frozen = self.monitors.get(monitor_index)?;
        let s = if frozen.info.scale > 0.0 {
            frozen.info.scale
        } else {
            1.0
        };
        let px_f = RectF::new(
            selection.x * s,
            selection.y * s,
            selection.width * s,
            selection.height * s,
        );
        let img_bounds = RectI::new(
            0,
            0,
            frozen.image.width() as i32,
            frozen.image.height() as i32,
        );
        let px = px_f.integral().intersect(img_bounds)?;

        let out_w = px.width as usize;
        let out_h = px.height as usize;
        let src_w = frozen.image.width() as usize;
        let src_data = frozen.image.data();
        let mut buf = vec![0u8; out_w * out_h * 4];

        for row in 0..out_h {
            let src_y = (px.y as usize) + row;
            let src_off = (src_y * src_w + (px.x as usize)) * 4;
            let dst_off = row * out_w * 4;
            buf[dst_off..dst_off + out_w * 4]
                .copy_from_slice(&src_data[src_off..src_off + out_w * 4]);
        }

        let cropped = RgbaImage::new(out_w as u32, out_h as u32, buf).ok()?;
        let snapped = RectF::new(
            px.x as f32 / s,
            px.y as f32 / s,
            px.width as f32 / s,
            px.height as f32 / s,
        );
        Some((cropped, snapped))
    }

    fn begin_create(&mut self, monitor_index: usize, local_pt: PointF) {
        self.active_monitor = Some(monitor_index);
        self.selection = None;
        self.hover = None;
        self.phase = OverlayPhase::Creating { start: local_pt };
        self.toolbar_visible = false;
        self.toolbar_layout = None;
    }

    fn window_rect_at(&self, monitor_index: usize, local_pt: PointF) -> Option<RectF> {
        let mon = &self.monitors.get(monitor_index)?.info;
        let s = if mon.scale > 0.0 { mon.scale } else { 1.0 };
        let global_px = PointI::new(
            mon.bounds_px.x + (local_pt.x * s).floor() as i32,
            mon.bounds_px.y + (local_pt.y * s).floor() as i32,
        );
        let win = self
            .windows
            .iter()
            .find(|w| w.bounds_px.contains_point(global_px))?;
        let clipped = win.bounds_px.intersect(mon.bounds_px)?;
        let local = RectF::new(
            (clipped.x - mon.bounds_px.x) as f32 / s,
            (clipped.y - mon.bounds_px.y) as f32 / s,
            clipped.width as f32 / s,
            clipped.height as f32 / s,
        )
        .rounded();
        if local.is_empty() {
            None
        } else {
            Some(local)
        }
    }

    fn update_magnifier(&mut self) {
        let Some((idx, pt)) = self.mouse else {
            self.magnifier = None;
            return;
        };
        let Some(frozen) = self.monitors.get(idx) else {
            self.magnifier = None;
            return;
        };
        let s = if frozen.info.scale > 0.0 {
            frozen.info.scale
        } else {
            1.0
        };
        let px = (pt.x * s).floor() as i32;
        let py = (pt.y * s).floor() as i32;
        if px >= 0 && py >= 0 {
            if let Some(color) = frozen.image.pixel(px as u32, py as u32) {
                self.magnifier = Some(MagnifierSample {
                    pixel_x: px,
                    pixel_y: py,
                    color,
                    hex: color.to_hex(),
                });
                return;
            }
        }
        self.magnifier = None;
    }

    fn show_toolbar(&mut self) {
        self.toolbar_visible = true;
        self.reposition_toolbar();
    }

    fn reposition_toolbar(&mut self) {
        let (Some(idx), Some(sel)) = (self.active_monitor, self.selection) else {
            self.toolbar_layout = None;
            return;
        };
        let info = &self.monitors[idx].info;
        let full = info.logical_bounds();
        let wa = info.logical_work_area();
        // When the selection fits within the taskbar-free work area (e.g., a maximized window),
        // position the toolbar within `work_area` so it never parks inside the Windows taskbar
        // strip even if Explorer raises `Shell_TrayWnd`.
        let bounds = if sel.max_y() <= wa.max_y() + 1.0 && sel.min_y() >= wa.min_y() - 1.0 {
            wa
        } else {
            full
        };
        self.toolbar_layout = Some(ToolbarLayout::positioned_for_selection(
            &self.toolbar_model,
            sel,
            bounds,
        ));
    }

    fn handle_toolbar_click(
        &mut self,
        kind: crate::toolbar::ToolbarItemKind,
        text: &dyn TextRasterizer,
    ) -> OverlayCommand {
        let ev = self.toolbar_model.click_item(kind);
        self.reposition_toolbar();
        match ev {
            ToolbarEvent::None => OverlayCommand::None,
            ToolbarEvent::ToolChanged(tool) => {
                if self.canvas.is_none() && tool.is_some() {
                    self.lock_selection();
                }
                if let Some(canvas) = self.canvas.as_mut() {
                    canvas.set_tool(tool);
                }
                self.reposition_toolbar();
                OverlayCommand::Redraw
            }
            ToolbarEvent::StyleChanged => {
                if let Some(canvas) = self.canvas.as_mut() {
                    canvas.set_style(
                        self.toolbar_model.color(),
                        self.toolbar_model.size,
                        self.toolbar_model.redaction_mode,
                    );
                }
                OverlayCommand::Redraw
            }
            ToolbarEvent::Action(action) => match action {
                ToolbarAction::Undo => {
                    if let Some(canvas) = self.canvas.as_mut() {
                        canvas.undo();
                    }
                    OverlayCommand::Redraw
                }
                ToolbarAction::Redo => {
                    if let Some(canvas) = self.canvas.as_mut() {
                        canvas.redo();
                    }
                    OverlayCommand::Redraw
                }
                ToolbarAction::Cancel => OverlayCommand::Finished(OverlayOutcome::Cancel),
                ToolbarAction::Save => self.confirm(ExportAction::Save, text),
                ToolbarAction::Done => self.confirm(ExportAction::Done, text),
                ToolbarAction::LongCapture | ToolbarAction::StartScroll => self.start_scroll(),
            },
        }
    }

    fn lock_selection(&mut self) {
        let (Some(idx), Some(sel)) = (self.active_monitor, self.selection) else {
            return;
        };
        let Some((cropped, snapped)) = self.crop_selection(idx, sel) else {
            return;
        };
        let scale = self.monitors[idx].info.scale;
        self.selection = Some(snapped);
        self.phase = OverlayPhase::Locked;
        let mut canvas = CanvasState::new(CanvasContent::new(cropped, scale));
        canvas.set_style(
            self.toolbar_model.color(),
            self.toolbar_model.size,
            self.toolbar_model.redaction_mode,
        );
        canvas.set_tool(self.toolbar_model.tool);
        self.canvas = Some(canvas);
        self.reposition_toolbar();
    }

    fn confirm(&mut self, action: ExportAction, text: &dyn TextRasterizer) -> OverlayCommand {
        let (Some(idx), Some(sel)) = (self.active_monitor, self.selection) else {
            return OverlayCommand::None;
        };
        let scale = self.monitors[idx].info.scale;
        let image = if let Some(canvas) = self.canvas.as_mut() {
            canvas.render(text)
        } else {
            self.crop_selection(idx, sel).map(|(img, _)| img)
        };
        match image {
            Some(image) => OverlayCommand::Finished(OverlayOutcome::Image {
                image,
                scale,
                action,
            }),
            None => OverlayCommand::Finished(OverlayOutcome::Cancel),
        }
    }

    fn start_scroll(&self) -> OverlayCommand {
        let (Some(idx), Some(sel)) = (self.active_monitor, self.selection) else {
            return OverlayCommand::Beep;
        };
        if sel.width < MIN_SCROLL_WIDTH || sel.height < MIN_SCROLL_HEIGHT {
            return OverlayCommand::Beep;
        }
        let mon = &self.monitors[idx].info;
        let s = if mon.scale > 0.0 { mon.scale } else { 1.0 };
        let local_px = RectF::new(sel.x * s, sel.y * s, sel.width * s, sel.height * s).integral();
        let mon_local_bounds = RectI::new(0, 0, mon.bounds_px.width, mon.bounds_px.height);
        let Some(clamped_local) = local_px.intersect(mon_local_bounds) else {
            return OverlayCommand::Beep;
        };
        let selection_px = clamped_local.offset(mon.bounds_px.x, mon.bounds_px.y);
        OverlayCommand::Finished(OverlayOutcome::Scroll {
            monitor_index: idx,
            selection_local: sel,
            selection_px,
        })
    }
}
