//! Context-aware floating toolbar model, layout calculation, and hit-testing.

use minishot_core::{PointF, RectF, SizeF};

use crate::model::{AnnotationColor, RedactionMode, SizeLevel, Tool, PALETTE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarVariant {
    Editor { long_capture: bool },
    /// Shown during long-screenshot region selection: "开始长截图" and Cancel.
    ScrollStart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Undo,
    Redo,
    LongCapture,
    StartScroll,
    Cancel,
    Save,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarItemKind {
    Tool(Tool),
    Action(ToolbarAction),
    ColorSwatch(usize),
    SizeDot(SizeLevel),
    RedactionModeBtn(RedactionMode),
    Separator,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarItem {
    /// Rectangle relative to the toolbar's own origin `(0, 0)` in logical DIPs.
    pub rect: RectF,
    pub kind: ToolbarItemKind,
    pub label: &'static str,
    pub tooltip: &'static str,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarEvent {
    None,
    ToolChanged(Option<Tool>),
    StyleChanged,
    Action(ToolbarAction),
}

#[derive(Debug, Clone)]
pub struct ToolbarModel {
    pub variant: ToolbarVariant,
    pub tool: Option<Tool>,
    pub color_index: usize,
    pub size: SizeLevel,
    pub redaction_mode: RedactionMode,
}

impl ToolbarModel {
    pub fn new(variant: ToolbarVariant) -> Self {
        Self {
            variant,
            tool: None,
            color_index: 0,
            size: SizeLevel::Medium,
            redaction_mode: RedactionMode::Rect,
        }
    }

    pub const fn color(&self) -> AnnotationColor {
        PALETTE[self.color_index % PALETTE.len()]
    }

    pub fn click_item(&mut self, kind: ToolbarItemKind) -> ToolbarEvent {
        let _ = kind;
        todo!("Stage 2 minishot-canvas: implement ToolbarModel::click_item")
    }
}

#[derive(Debug, Clone)]
pub struct ToolbarLayout {
    /// Top-left position in host (monitor or window) logical DIP coordinates.
    pub origin: PointF,
    pub size: SizeF,
    pub items: Vec<ToolbarItem>,
}

impl ToolbarLayout {
    pub fn bounds(&self) -> RectF {
        RectF::new(
            self.origin.x,
            self.origin.y,
            self.size.width,
            self.size.height,
        )
    }

    /// Computes item layout at origin `(0, 0)`.
    pub fn compute(model: &ToolbarModel) -> Self {
        let _ = model;
        todo!("Stage 2 minishot-canvas: implement ToolbarLayout::compute")
    }

    /// Places toolbar below-right of `selection`, flipping above or inside bottom if clipped by `screen_bounds`.
    pub fn positioned_for_selection(
        model: &ToolbarModel,
        selection: RectF,
        screen_bounds: RectF,
    ) -> Self {
        let _ = (model, selection, screen_bounds);
        todo!("Stage 2 minishot-canvas: implement ToolbarLayout::positioned_for_selection")
    }

    /// Hit-tests `host_point` (in the same coordinate space as `self.origin`).
    pub fn hit_test(&self, host_point: PointF) -> Option<&ToolbarItem> {
        let _ = host_point;
        todo!("Stage 2 minishot-canvas: implement ToolbarLayout::hit_test")
    }
}
