//! Context-aware floating toolbar model, layout calculation, and hit-testing.

use minishot_core::{PointF, RectF, SizeF};

use crate::model::{AnnotationColor, RedactionMode, SizeLevel, Tool, PALETTE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarVariant {
    Editor {
        long_capture: bool,
    },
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
        match kind {
            ToolbarItemKind::Tool(t) => {
                self.tool = if self.tool == Some(t) { None } else { Some(t) };
                ToolbarEvent::ToolChanged(self.tool)
            }
            ToolbarItemKind::ColorSwatch(idx) => {
                self.color_index = idx % PALETTE.len();
                ToolbarEvent::StyleChanged
            }
            ToolbarItemKind::SizeDot(level) => {
                self.size = level;
                ToolbarEvent::StyleChanged
            }
            ToolbarItemKind::RedactionModeBtn(mode) => {
                self.redaction_mode = mode;
                ToolbarEvent::StyleChanged
            }
            ToolbarItemKind::Action(action) => ToolbarEvent::Action(action),
            ToolbarItemKind::Separator => ToolbarEvent::None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolbarLayout {
    /// Top-left position in host (monitor or window) logical DIP coordinates.
    pub origin: PointF,
    pub size: SizeF,
    pub items: Vec<ToolbarItem>,
}

const COLOR_NAMES: [&str; 7] = ["红色", "橙色", "黄色", "绿色", "蓝色", "黑色", "白色"];
const SIZE_NAMES: [&str; 3] = ["细", "中", "粗"];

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
        let pad = 5.0_f32;
        let btn = 28.0_f32;
        let sep_w = 9.0_f32;
        let mut items = Vec::new();

        let mut x = pad;
        let mut push_row1 = |kind: ToolbarItemKind,
                             w: f32,
                             h: f32,
                             label: &'static str,
                             tooltip: &'static str,
                             active: bool| {
            let y = pad + (btn - h) * 0.5;
            items.push(ToolbarItem {
                rect: RectF::new(x, y, w, h),
                kind,
                label,
                tooltip,
                active,
            });
            x += w + 2.0;
        };

        match model.variant {
            ToolbarVariant::ScrollStart => {
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::StartScroll),
                    108.0,
                    btn,
                    "开始长截图",
                    "开始长截图 (Enter 或 S)",
                    true,
                );
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::Cancel),
                    btn,
                    btn,
                    "取消",
                    "取消 (Esc)",
                    false,
                );
                let total_w = (x - 2.0 + pad).max(pad * 2.0);
                let total_h = pad * 2.0 + btn;
                return Self {
                    origin: PointF::new(0.0, 0.0),
                    size: SizeF::new(total_w, total_h),
                    items,
                };
            }
            ToolbarVariant::Editor { long_capture } => {
                for t in Tool::ALL {
                    push_row1(
                        ToolbarItemKind::Tool(t),
                        btn,
                        btn,
                        t.tooltip(),
                        t.tooltip(),
                        model.tool == Some(t),
                    );
                    if t == Tool::Counter {
                        push_row1(ToolbarItemKind::Separator, sep_w, 18.0, "", "", false);
                    }
                }
                push_row1(ToolbarItemKind::Separator, sep_w, 18.0, "", "", false);
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::Undo),
                    btn,
                    btn,
                    "撤销",
                    "撤销 (Ctrl+Z)",
                    false,
                );
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::Redo),
                    btn,
                    btn,
                    "重做",
                    "重做 (Ctrl+Shift+Z)",
                    false,
                );
                push_row1(ToolbarItemKind::Separator, sep_w, 18.0, "", "", false);
                if long_capture {
                    push_row1(
                        ToolbarItemKind::Action(ToolbarAction::LongCapture),
                        btn,
                        btn,
                        "长截图",
                        "长截图 (S)",
                        false,
                    );
                    push_row1(ToolbarItemKind::Separator, sep_w, 18.0, "", "", false);
                }
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::Cancel),
                    btn,
                    btn,
                    "取消",
                    "取消 (Esc)",
                    false,
                );
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::Save),
                    btn,
                    btn,
                    "保存",
                    "保存到文件 (Ctrl+S)",
                    false,
                );
                push_row1(
                    ToolbarItemKind::Action(ToolbarAction::Done),
                    btn,
                    btn,
                    "完成",
                    "完成 (Enter 或双击)",
                    false,
                );
            }
        }

        let mut total_w = (x - 2.0 + pad).max(pad * 2.0);
        let mut total_h = pad * 2.0 + btn;

        // Dynamic Row 2: shown whenever an annotation or redaction tool is active.
        if let Some(tool) = model.tool {
            let row_y = total_h - 2.0;
            let row_h = 26.0_f32;
            let mut sx = pad;
            let mut push_row2 = |kind: ToolbarItemKind,
                                 w: f32,
                                 h: f32,
                                 label: &'static str,
                                 tooltip: &'static str,
                                 active: bool| {
                let y = row_y + (row_h - h) * 0.5;
                items.push(ToolbarItem {
                    rect: RectF::new(sx, y, w, h),
                    kind,
                    label,
                    tooltip,
                    active,
                });
                sx += w + 3.0;
            };

            if tool.is_redaction() {
                for level in SizeLevel::ALL {
                    let tip = SIZE_NAMES[level.index()];
                    push_row2(
                        ToolbarItemKind::SizeDot(level),
                        24.0,
                        22.0,
                        tip,
                        tip,
                        model.size == level,
                    );
                }
                push_row2(ToolbarItemKind::Separator, sep_w, 16.0, "", "", false);
                push_row2(
                    ToolbarItemKind::RedactionModeBtn(RedactionMode::Rect),
                    42.0,
                    22.0,
                    "矩形",
                    "矩形",
                    model.redaction_mode == RedactionMode::Rect,
                );
                push_row2(
                    ToolbarItemKind::RedactionModeBtn(RedactionMode::Brush),
                    42.0,
                    22.0,
                    "涂抹",
                    "涂抹",
                    model.redaction_mode == RedactionMode::Brush,
                );
            } else {
                let active_color = model.color_index % PALETTE.len();
                for (i, &name) in COLOR_NAMES.iter().enumerate() {
                    push_row2(
                        ToolbarItemKind::ColorSwatch(i),
                        22.0,
                        22.0,
                        name,
                        name,
                        active_color == i,
                    );
                }
                push_row2(ToolbarItemKind::Separator, sep_w, 16.0, "", "", false);
                for level in SizeLevel::ALL {
                    let tip = SIZE_NAMES[level.index()];
                    push_row2(
                        ToolbarItemKind::SizeDot(level),
                        24.0,
                        22.0,
                        tip,
                        tip,
                        model.size == level,
                    );
                }
            }

            total_w = total_w.max(sx - 3.0 + pad);
            total_h = row_y + row_h + pad;
        }

        Self {
            origin: PointF::new(0.0, 0.0),
            size: SizeF::new(total_w, total_h),
            items,
        }
    }

    /// Places toolbar below-right of `selection`, flipping above or inside bottom if clipped by `screen_bounds`.
    pub fn positioned_for_selection(
        model: &ToolbarModel,
        selection: RectF,
        screen_bounds: RectF,
    ) -> Self {
        let mut layout = Self::compute(model);
        let gap = 6.0_f32;
        let margin = 4.0_f32;

        let min_x = screen_bounds.min_x() + margin;
        let max_x = (screen_bounds.max_x() - layout.size.width - margin).max(min_x);
        let x = (selection.max_x() - layout.size.width)
            .min(max_x)
            .max(min_x);

        let min_y = screen_bounds.min_y() + margin;
        let max_y = (screen_bounds.max_y() - layout.size.height - margin).max(min_y);

        // Priority 1: below selection (top-left origin: larger y is lower).
        let mut y = selection.max_y() + gap;
        if y + layout.size.height > screen_bounds.max_y() - margin {
            // Priority 2: above selection.
            y = selection.min_y() - gap - layout.size.height;
            if y < min_y {
                // Priority 3: inside bottom of selection, clamped within screen bounds.
                y = (selection.max_y() - gap - layout.size.height)
                    .min(max_y)
                    .max(min_y);
            }
        }

        layout.origin = PointF::new(x.round(), y.round());
        layout
    }

    /// Hit-tests `host_point` (in the same coordinate space as `self.origin`).
    pub fn hit_test(&self, host_point: PointF) -> Option<&ToolbarItem> {
        if !self.bounds().contains(host_point) {
            return None;
        }
        let local = PointF::new(host_point.x - self.origin.x, host_point.y - self.origin.y);
        self.items
            .iter()
            .find(|item| item.kind != ToolbarItemKind::Separator && item.rect.contains(local))
    }
}
