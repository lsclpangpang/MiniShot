//! Interactive annotation canvas state machine (shared by fullscreen overlay and long-shot editor).

use minishot_core::{PointF, RectF, RgbaColor, RgbaImage};

use crate::model::{
    Annotation, AnnotationColor, AnnotationId, AnnotationKind, CanvasContent, RedactionKind,
    RedactionMode, ShapeKind, SizeLevel, Tool, MAX_UNDO_STEPS, PALETTE, TEXT_SIZES,
};
use crate::render::Renderer;
use crate::text::{TextRasterizer, TextStyle};

/// Active inline text-editing session synchronized with the native Win32 multiline `EDIT` box.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEditState {
    pub annotation_id: Option<AnnotationId>,
    /// Top-left corner in canvas logical DIPs.
    pub origin: PointF,
    pub text: String,
    pub color: AnnotationColor,
    pub size: SizeLevel,
    pub is_new: bool,
}

#[derive(Debug, Clone)]
enum DragState {
    None,
    Create(AnnotationId),
    Move {
        last: PointF,
    },
    Handle {
        index: usize,
        /// Fixed opposite corner when dragging a rectangular/ellipse/rect-redaction corner handle.
        anchor: Option<PointF>,
    },
}

pub struct CanvasState {
    content: CanvasContent,
    annotations: Vec<Annotation>,
    tool: Option<Tool>,
    color: AnnotationColor,
    size: SizeLevel,
    redaction_mode: RedactionMode,
    selected: Option<AnnotationId>,
    editing_text: Option<TextEditState>,
    text_snapshot: Option<Vec<Annotation>>,
    pending_snapshot: Option<Vec<Annotation>>,
    undo_stack: Vec<Vec<Annotation>>,
    redo_stack: Vec<Vec<Annotation>>,
    drag: DragState,
    /// Tracks a single-click (non-dragged) Pen / Highlighter / brush-redaction dot from Click 1
    /// so double-click-to-complete automatically rolls it back before export.
    last_single_click_dot: Option<(AnnotationId, PointF)>,
    /// Prevents a double-click whose Click 1 just committed an active inline text edit from
    /// immediately completing the screenshot on Click 2.
    suppress_next_double_click: bool,
    next_id: u64,
}

fn single_click_dot_center(ann: &Annotation) -> Option<PointF> {
    let pts = match &ann.kind {
        AnnotationKind::Pen { points, .. } => points.as_slice(),
        AnnotationKind::Redaction {
            points: Some(points),
            ..
        } => points.as_slice(),
        _ => return None,
    };
    let first = *pts.first()?;
    if pts.iter().all(|p| p.distance_to(first) < 4.0) {
        Some(first)
    } else {
        None
    }
}

impl CanvasState {
    pub fn new(content: CanvasContent) -> Self {
        Self {
            content,
            annotations: Vec::new(),
            tool: None,
            color: PALETTE[0],
            size: SizeLevel::Medium,
            redaction_mode: RedactionMode::Rect,
            selected: None,
            editing_text: None,
            text_snapshot: None,
            pending_snapshot: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            drag: DragState::None,
            last_single_click_dot: None,
            suppress_next_double_click: false,
            next_id: 1,
        }
    }

    pub fn content(&self) -> &CanvasContent {
        &self.content
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    pub const fn tool(&self) -> Option<Tool> {
        self.tool
    }

    pub const fn color(&self) -> AnnotationColor {
        self.color
    }

    pub const fn size(&self) -> SizeLevel {
        self.size
    }

    pub const fn redaction_mode(&self) -> RedactionMode {
        self.redaction_mode
    }

    pub const fn selected(&self) -> Option<AnnotationId> {
        self.selected
    }

    pub fn editing_text(&self) -> Option<&TextEditState> {
        self.editing_text.as_ref()
    }

    pub const fn is_editing_text(&self) -> bool {
        self.editing_text.is_some()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn set_tool(&mut self, tool: Option<Tool>) {
        if self.tool != tool {
            self.last_single_click_dot = None;
            self.suppress_next_double_click = false;
            let _ = self.commit_text();
            self.tool = tool;
        }
    }

    /// Updates active style and applies it to the currently edited text or selected annotation.
    pub fn set_style(
        &mut self,
        color: AnnotationColor,
        size: SizeLevel,
        redaction_mode: RedactionMode,
    ) {
        self.last_single_click_dot = None;
        self.color = color;
        self.size = size;
        self.redaction_mode = redaction_mode;

        if let Some(edit) = &mut self.editing_text {
            edit.color = color;
            edit.size = size;
            return;
        }

        let Some(sel_id) = self.selected else {
            return;
        };
        let needs_update = self
            .annotations
            .iter()
            .find(|a| a.id == sel_id)
            .is_some_and(|a| (!a.is_redaction() && a.color != color) || a.size != size);

        if needs_update {
            let snap = self.snapshot();
            self.push_undo(snap);
            if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == sel_id) {
                if !ann.is_redaction() {
                    ann.color = color;
                }
                ann.size = size;
            }
        }
    }

    /// Checks whether a double-click at canvas-local point `p` should complete/confirm capture
    /// instead of being handled as canvas editing.
    ///
    /// Returns `false` when:
    /// - an inline text editor is active (or was just committed by Click 1 of this double-click),
    /// - the active tool is a single-click placement tool (`Tool::Text` or `Tool::Counter`), or
    /// - the topmost hit annotation at `p` is an existing `Text` annotation (preserving
    ///   double-click-to-re-edit text).
    ///
    /// When returning `true`, any stray single-point `Pen`/`Highlighter`/brush-redaction dot left
    /// by Click 1 of the same double-click (within 8 DIP) is rolled back automatically.
    pub fn try_double_click_confirm(&mut self, p: PointF, text: &dyn TextRasterizer) -> bool {
        if self.editing_text.is_some() {
            return false;
        }
        if self.suppress_next_double_click {
            self.suppress_next_double_click = false;
            return false;
        }
        if matches!(self.tool, Some(Tool::Text | Tool::Counter)) {
            return false;
        }
        let scale = self.content.scale();
        let hits_text = Renderer::ordered(&self.annotations)
            .into_iter()
            .rev()
            .find(|a| !a.hidden && a.hit_test_at_scale(p, text, scale))
            .is_some_and(|a| matches!(a.kind, AnnotationKind::Text { .. }));
        if hits_text {
            return false;
        }

        if let Some((dot_id, dot_pt)) = self.last_single_click_dot.take() {
            if dot_pt.distance_to(p) <= 8.0
                && self.annotations.last().is_some_and(|a| a.id == dot_id)
            {
                self.annotations.pop();
                let _ = self.undo_stack.pop();
                if self.selected == Some(dot_id) {
                    self.selected = None;
                }
            }
        }
        self.drag = DragState::None;
        self.pending_snapshot = None;
        true
    }

    /// Returns `true` if state changed and a redraw is needed.
    pub fn mouse_down(&mut self, p: PointF, click_count: u32, text: &dyn TextRasterizer) -> bool {
        self.last_single_click_dot = None;
        if self.editing_text.is_some() {
            self.commit_text();
            self.suppress_next_double_click = click_count == 1;
            return true;
        }
        self.suppress_next_double_click = false;

        // 1. Check resize handles on the currently selected annotation first (7px hit radius).
        if let Some(sel_id) = self.selected {
            if let Some(ann) = self
                .annotations
                .iter()
                .find(|a| a.id == sel_id && !a.hidden)
            {
                let handles = ann.handles();
                if let Some(idx) = handles.iter().position(|h| h.distance_to(p) <= 7.0) {
                    let anchor = match &ann.kind {
                        AnnotationKind::Shape {
                            kind: ShapeKind::Rect | ShapeKind::Ellipse,
                            start,
                            end,
                        }
                        | AnnotationKind::Redaction {
                            start,
                            end,
                            points: None,
                            ..
                        } => {
                            let corners = RectF::from_points(*start, *end).corners();
                            Some(corners[(idx + 2) % 4])
                        }
                        _ => None,
                    };
                    self.pending_snapshot = Some(self.snapshot());
                    self.drag = DragState::Handle { index: idx, anchor };
                    return true;
                }
            }
        }

        // 2. Hit-test existing annotations from topmost visual layer downward.
        let scale = self.content.scale();
        let hit_id = Renderer::ordered(&self.annotations)
            .into_iter()
            .rev()
            .find(|a| !a.hidden && a.hit_test_at_scale(p, text, scale))
            .map(|a| a.id);

        if let Some(id) = hit_id {
            self.selected = Some(id);
            if click_count >= 2 {
                if let Some(idx) = self.annotations.iter().position(|a| a.id == id) {
                    if let AnnotationKind::Text { origin, text: body } = &self.annotations[idx].kind
                    {
                        let edit = TextEditState {
                            annotation_id: Some(id),
                            origin: *origin,
                            text: body.clone(),
                            color: self.annotations[idx].color,
                            size: self.annotations[idx].size,
                            is_new: false,
                        };
                        self.text_snapshot = Some(self.snapshot());
                        self.annotations[idx].hidden = true;
                        self.selected = None;
                        self.editing_text = Some(edit);
                        self.drag = DragState::None;
                        return true;
                    }
                }
            }
            self.pending_snapshot = Some(self.snapshot());
            self.drag = DragState::Move { last: p };
            return true;
        }

        // 3. Clicked empty space: deselect, and if a tool is active, begin creating.
        let had_selected = self.selected.take().is_some();
        let Some(tool) = self.tool else {
            return had_selected;
        };

        if tool == Tool::Text {
            let font_size = TEXT_SIZES[self.size.index()];
            let scale = self.content.scale();
            let style = TextStyle::new(font_size, true, self.color, scale);
            let line_h = text
                .measure(" ", style)
                .line_height
                .max(text.default_line_height(font_size));
            let origin = PointF::new(p.x, p.y - line_h * 0.5);
            self.text_snapshot = Some(self.snapshot());
            self.editing_text = Some(TextEditState {
                annotation_id: None,
                origin,
                text: String::new(),
                color: self.color,
                size: self.size,
                is_new: true,
            });
            self.drag = DragState::None;
            return true;
        }

        let id = self.alloc_id();
        let ann = match tool {
            Tool::Rect => Annotation::new(
                id,
                self.color,
                self.size,
                AnnotationKind::Shape {
                    kind: ShapeKind::Rect,
                    start: p,
                    end: p,
                },
            ),
            Tool::Ellipse => Annotation::new(
                id,
                self.color,
                self.size,
                AnnotationKind::Shape {
                    kind: ShapeKind::Ellipse,
                    start: p,
                    end: p,
                },
            ),
            Tool::Line => Annotation::new(
                id,
                self.color,
                self.size,
                AnnotationKind::Shape {
                    kind: ShapeKind::Line,
                    start: p,
                    end: p,
                },
            ),
            Tool::Arrow => Annotation::new(
                id,
                self.color,
                self.size,
                AnnotationKind::Shape {
                    kind: ShapeKind::Arrow,
                    start: p,
                    end: p,
                },
            ),
            Tool::Pen => Annotation::new(
                id,
                self.color,
                self.size,
                AnnotationKind::Pen {
                    points: vec![p],
                    highlighter: false,
                },
            ),
            Tool::Highlighter => Annotation::new(
                id,
                self.color,
                self.size,
                AnnotationKind::Pen {
                    points: vec![p],
                    highlighter: true,
                },
            ),
            Tool::Mosaic | Tool::Blur => {
                let kind = if tool == Tool::Mosaic {
                    RedactionKind::Mosaic
                } else {
                    RedactionKind::Blur
                };
                let points = match self.redaction_mode {
                    RedactionMode::Rect => None,
                    RedactionMode::Brush => Some(vec![p]),
                };
                Annotation::new(
                    id,
                    RgbaColor::TRANSPARENT,
                    self.size,
                    AnnotationKind::Redaction {
                        kind,
                        start: p,
                        end: p,
                        points,
                    },
                )
            }
            Tool::Counter => {
                let next_num = self
                    .annotations
                    .iter()
                    .filter_map(|a| match a.kind {
                        AnnotationKind::Counter { number, .. } => Some(number),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0)
                    + 1;
                Annotation::new(
                    id,
                    self.color,
                    self.size,
                    AnnotationKind::Counter {
                        center: p,
                        number: next_num,
                    },
                )
            }
            Tool::Text => unreachable!(),
        };

        let snap = self.snapshot();
        self.push_undo(snap);
        self.annotations.push(ann);

        if tool == Tool::Counter {
            self.selected = Some(id);
            self.drag = DragState::Move { last: p };
        } else {
            self.drag = DragState::Create(id);
        }
        true
    }

    pub fn mouse_move(&mut self, p: PointF, shift: bool) -> bool {
        match self.drag.clone() {
            DragState::None => false,
            DragState::Create(id) => {
                let Some(ann) = self.annotations.iter_mut().find(|a| a.id == id) else {
                    return false;
                };
                match &mut ann.kind {
                    AnnotationKind::Shape { kind, start, end } => {
                        *end = if shift {
                            Annotation::constrain_point(*start, p, *kind)
                        } else {
                            p
                        };
                    }
                    AnnotationKind::Pen { points, .. } => {
                        points.push(p);
                    }
                    AnnotationKind::Redaction { end, points, .. } => {
                        if let Some(pts) = points {
                            pts.push(p);
                        } else {
                            *end = p;
                        }
                    }
                    AnnotationKind::Text { .. } | AnnotationKind::Counter { .. } => {}
                }
                true
            }
            DragState::Move { last } => {
                let Some(sel_id) = self.selected else {
                    return false;
                };
                self.commit_pending_snapshot();
                if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == sel_id) {
                    ann.move_by(p.x - last.x, p.y - last.y);
                }
                self.drag = DragState::Move { last: p };
                true
            }
            DragState::Handle { index, anchor } => {
                let Some(sel_id) = self.selected else {
                    return false;
                };
                self.commit_pending_snapshot();
                if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == sel_id) {
                    if let Some(anc) = anchor {
                        match &mut ann.kind {
                            AnnotationKind::Shape { kind, start, end } => {
                                *start = anc;
                                *end = if shift {
                                    Annotation::constrain_point(anc, p, *kind)
                                } else {
                                    p
                                };
                            }
                            AnnotationKind::Redaction {
                                start,
                                end,
                                points: None,
                                ..
                            } => {
                                *start = anc;
                                *end = p;
                            }
                            _ => ann.move_handle(index, p),
                        }
                    } else if shift {
                        match &mut ann.kind {
                            AnnotationKind::Shape {
                                kind: kind @ (ShapeKind::Line | ShapeKind::Arrow),
                                start,
                                end,
                            } => {
                                if index == 0 {
                                    *start = Annotation::constrain_point(*end, p, *kind);
                                } else {
                                    *end = Annotation::constrain_point(*start, p, *kind);
                                }
                            }
                            _ => ann.move_handle(index, p),
                        }
                    } else {
                        ann.move_handle(index, p);
                    }
                }
                true
            }
        }
    }

    pub fn mouse_up(&mut self, _p: PointF) -> bool {
        let prev = std::mem::replace(&mut self.drag, DragState::None);
        self.pending_snapshot = None;
        self.last_single_click_dot = None;
        match prev {
            DragState::Create(id) => {
                if let Some(idx) = self.annotations.iter().position(|a| a.id == id) {
                    if self.annotations[idx].is_trivial() {
                        self.annotations.remove(idx);
                        let _ = self.undo_stack.pop();
                    } else {
                        if let Some(dot_pt) = single_click_dot_center(&self.annotations[idx]) {
                            self.last_single_click_dot = Some((id, dot_pt));
                        }
                        if !matches!(self.annotations[idx].kind, AnnotationKind::Pen { .. }) {
                            self.selected = Some(id);
                        }
                    }
                }
                true
            }
            DragState::Move { .. } | DragState::Handle { .. } => true,
            DragState::None => false,
        }
    }

    pub fn update_editing_text(&mut self, new_text: String) {
        if let Some(edit) = &mut self.editing_text {
            edit.text = new_text;
        }
    }

    /// Computes the logical box for positioning the native inline text editor.
    pub fn editing_text_rect(&self, text: &dyn TextRasterizer) -> Option<RectF> {
        let edit = self.editing_text.as_ref()?;
        let font_size = TEXT_SIZES[edit.size.index()];
        let scale = self.content.scale();
        let style = TextStyle::new(font_size, true, edit.color, scale);
        let metrics = text.measure(&edit.text, style);
        let line_h = metrics.line_height.max(text.default_line_height(font_size));
        let w = (metrics.width + 12.0).max(40.0);
        let h = metrics.height.max(line_h);
        Some(RectF::new(edit.origin.x, edit.origin.y, w, h))
    }

    pub fn commit_text(&mut self) -> bool {
        let Some(edit) = self.editing_text.take() else {
            return false;
        };
        self.last_single_click_dot = None;
        let before = self.text_snapshot.take().unwrap_or_default();

        if edit.text.trim().is_empty() {
            if !edit.is_new {
                if let Some(id) = edit.annotation_id {
                    self.push_undo(before);
                    self.annotations.retain(|a| a.id != id);
                }
            }
        } else if edit.is_new {
            let id = self.alloc_id();
            self.push_undo(before);
            self.annotations.push(Annotation::new(
                id,
                edit.color,
                edit.size,
                AnnotationKind::Text {
                    origin: edit.origin,
                    text: edit.text,
                },
            ));
        } else if let Some(id) = edit.annotation_id {
            let changed = self.annotations.iter().find(|a| a.id == id).is_some_and(|a| {
                a.color != edit.color
                    || a.size != edit.size
                    || matches!(&a.kind, AnnotationKind::Text { text, .. } if *text != edit.text)
            });
            if changed {
                self.push_undo(before);
            }
            if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == id) {
                ann.hidden = false;
                ann.color = edit.color;
                ann.size = edit.size;
                if let AnnotationKind::Text { text, .. } = &mut ann.kind {
                    *text = edit.text;
                }
            }
        }
        true
    }

    pub fn cancel_text(&mut self) -> bool {
        let Some(edit) = self.editing_text.take() else {
            return false;
        };
        self.last_single_click_dot = None;
        self.text_snapshot = None;
        if !edit.is_new {
            if let Some(id) = edit.annotation_id {
                if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == id) {
                    ann.hidden = false;
                }
            }
        }
        true
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(sel_id) = self.selected.take() else {
            return false;
        };
        self.last_single_click_dot = None;
        let snap = self.snapshot();
        self.push_undo(snap);
        self.annotations.retain(|a| a.id != sel_id);
        true
    }

    pub fn deselect(&mut self) -> bool {
        if self.selected.is_some() {
            self.selected = None;
            true
        } else {
            false
        }
    }

    pub fn nudge_selected(&mut self, dx: f32, dy: f32) -> bool {
        let Some(sel_id) = self.selected else {
            return false;
        };
        self.last_single_click_dot = None;
        let snap = self.snapshot();
        self.push_undo(snap);
        if let Some(ann) = self.annotations.iter_mut().find(|a| a.id == sel_id) {
            ann.move_by(dx, dy);
            true
        } else {
            false
        }
    }

    pub fn undo(&mut self) -> bool {
        self.last_single_click_dot = None;
        let _ = self.commit_text();
        let Some(previous) = self.undo_stack.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.annotations, previous);
        self.redo_stack.push(current);
        self.selected = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        self.last_single_click_dot = None;
        let _ = self.commit_text();
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.annotations, next);
        self.undo_stack.push(current);
        self.selected = None;
        true
    }

    /// Commits any pending inline text and composites the final image at physical pixel scale.
    pub fn render(&mut self, text: &dyn TextRasterizer) -> Option<RgbaImage> {
        let _ = self.commit_text();
        Renderer::render_final(&self.content, &self.annotations, text)
    }

    fn snapshot(&self) -> Vec<Annotation> {
        self.annotations
            .iter()
            .map(|a| {
                let mut cloned = a.clone();
                cloned.hidden = false;
                cloned
            })
            .collect()
    }

    fn push_undo(&mut self, snapshot: Vec<Annotation>) {
        self.undo_stack.push(snapshot);
        self.redo_stack.clear();
        if self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
    }

    fn commit_pending_snapshot(&mut self) {
        if let Some(snap) = self.pending_snapshot.take() {
            self.push_undo(snap);
        }
    }

    fn alloc_id(&mut self) -> AnnotationId {
        let id = AnnotationId(self.next_id);
        self.next_id += 1;
        id
    }
}
