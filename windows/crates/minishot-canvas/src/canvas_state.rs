//! Interactive annotation canvas state machine (shared by fullscreen overlay and long-shot editor).

use minishot_core::{PointF, RectF, RgbaImage};

use crate::model::{
    Annotation, AnnotationColor, AnnotationId, CanvasContent, RedactionMode, SizeLevel, Tool,
    PALETTE,
};
use crate::text::TextRasterizer;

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

#[allow(dead_code)]
#[derive(Debug, Clone)]
enum DragState {
    None,
    Create(AnnotationId),
    Move { last: PointF },
    Handle { index: usize },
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
    next_id: u64,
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
        let _ = (color, size, redaction_mode);
        todo!("Stage 2 minishot-canvas: implement CanvasState::set_style")
    }

    /// Returns `true` if state changed and a redraw is needed.
    pub fn mouse_down(
        &mut self,
        p: PointF,
        click_count: u32,
        text: &dyn TextRasterizer,
    ) -> bool {
        let _ = (p, click_count, text);
        todo!("Stage 2 minishot-canvas: implement CanvasState::mouse_down")
    }

    pub fn mouse_move(&mut self, p: PointF, shift: bool) -> bool {
        let _ = (p, shift);
        todo!("Stage 2 minishot-canvas: implement CanvasState::mouse_move")
    }

    pub fn mouse_up(&mut self, p: PointF) -> bool {
        let _ = p;
        todo!("Stage 2 minishot-canvas: implement CanvasState::mouse_up")
    }

    pub fn update_editing_text(&mut self, new_text: String) {
        if let Some(edit) = &mut self.editing_text {
            edit.text = new_text;
        }
    }

    /// Computes the logical box for positioning the native inline text editor.
    pub fn editing_text_rect(&self, text: &dyn TextRasterizer) -> Option<RectF> {
        let _ = text;
        todo!("Stage 2 minishot-canvas: implement CanvasState::editing_text_rect")
    }

    pub fn commit_text(&mut self) -> bool {
        todo!("Stage 2 minishot-canvas: implement CanvasState::commit_text")
    }

    pub fn cancel_text(&mut self) -> bool {
        todo!("Stage 2 minishot-canvas: implement CanvasState::cancel_text")
    }

    pub fn delete_selected(&mut self) -> bool {
        todo!("Stage 2 minishot-canvas: implement CanvasState::delete_selected")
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
        let _ = (dx, dy);
        todo!("Stage 2 minishot-canvas: implement CanvasState::nudge_selected")
    }

    pub fn undo(&mut self) -> bool {
        todo!("Stage 2 minishot-canvas: implement CanvasState::undo")
    }

    pub fn redo(&mut self) -> bool {
        todo!("Stage 2 minishot-canvas: implement CanvasState::redo")
    }

    /// Commits any pending inline text and composites the final image at physical pixel scale.
    pub fn render(&mut self, text: &dyn TextRasterizer) -> Option<RgbaImage> {
        let _ = text;
        todo!("Stage 2 minishot-canvas: implement CanvasState::render")
    }

    #[allow(dead_code)]
    fn alloc_id(&mut self) -> AnnotationId {
        let id = AnnotationId(self.next_id);
        self.next_id += 1;
        id
    }

    #[allow(dead_code)]
    fn _keep_fields_referenced(&self) {
        let _ = (
            &self.text_snapshot,
            &self.pending_snapshot,
            &self.drag,
        );
    }
}
