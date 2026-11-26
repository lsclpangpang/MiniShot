//! Platform-independent annotation model, redaction filters, `tiny-skia` 2D vector renderer,
//! interactive canvas/undo state machine, fullscreen overlay state machine, and floating toolbar layout.

pub mod canvas_state;
pub mod filters;
pub mod model;
pub mod overlay;
pub mod render;
pub mod text;
pub mod toolbar;

pub use canvas_state::{CanvasState, TextEditState};
pub use model::{
    Annotation, AnnotationColor, AnnotationId, AnnotationKind, CanvasContent, RedactionEffect,
    RedactionKind, RedactionMode, ShapeKind, SizeLevel, Tool, BLUR_RADII, COUNTER_RADII,
    HIGHLIGHTER_ALPHA, HIGHLIGHTER_WIDTHS, MAX_UNDO_STEPS, MOSAIC_BLOCKS, PALETTE,
    REDACTION_BRUSH_WIDTHS, STROKE_WIDTHS, TEXT_SIZES,
};
pub use overlay::{
    FrozenMonitor, MagnifierSample, MonitorInfo, OverlayCommand, OverlayCursor, OverlayKey,
    OverlayMode, OverlayOutcome, OverlayPhase, OverlayState, SelectionHandle, WindowRect,
    MAGNIFIER_CELLS, MAGNIFIER_ZOOM, MIN_SCROLL_HEIGHT, MIN_SCROLL_WIDTH,
};
pub use render::Renderer;
pub use text::{FallbackTextRasterizer, RasterizedGlyphs, TextMetrics, TextRasterizer, TextStyle};
pub use toolbar::{
    ToolbarAction, ToolbarEvent, ToolbarItem, ToolbarItemKind, ToolbarLayout, ToolbarModel,
    ToolbarVariant,
};
