//! Annotation data model, parity constants, and `CanvasContent` base image wrapper.

use minishot_core::{PointF, RectF, RgbaColor, RgbaImage, SizeF};

use crate::text::TextRasterizer;

/// Alias for annotation colors (straight sRGB RGBA8).
pub type AnnotationColor = RgbaColor;

/// 7-color palette matching macOS `Toolbar.palette`:
/// `[.systemRed, .systemOrange, .systemYellow, .systemGreen, .systemBlue, .black, .white]`.
pub const PALETTE: [AnnotationColor; 7] = [
    RgbaColor::rgb(255, 59, 48),  // Red
    RgbaColor::rgb(255, 149, 0),  // Orange
    RgbaColor::rgb(255, 204, 0),  // Yellow
    RgbaColor::rgb(52, 199, 89),  // Green
    RgbaColor::rgb(0, 122, 255),  // Blue
    RgbaColor::rgb(0, 0, 0),      // Black
    RgbaColor::rgb(255, 255, 255), // White
];

pub const STROKE_WIDTHS: [f32; 3] = [2.0, 4.0, 7.0];
pub const HIGHLIGHTER_WIDTHS: [f32; 3] = [10.0, 18.0, 28.0];
pub const HIGHLIGHTER_ALPHA: f32 = 0.45;
pub const TEXT_SIZES: [f32; 3] = [16.0, 24.0, 36.0];
pub const COUNTER_RADII: [f32; 3] = [10.0, 13.0, 17.0];
pub const MOSAIC_BLOCKS: [f32; 3] = [6.0, 10.0, 16.0];
pub const BLUR_RADII: [f32; 3] = [5.0, 10.0, 18.0];
pub const REDACTION_BRUSH_WIDTHS: [f32; 3] = [16.0, 28.0, 44.0];
pub const MAX_UNDO_STEPS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Highlighter,
    Text,
    Counter,
    Mosaic,
    Blur,
}

impl Tool {
    pub const ALL: [Self; 10] = [
        Self::Rect,
        Self::Ellipse,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Highlighter,
        Self::Text,
        Self::Counter,
        Self::Mosaic,
        Self::Blur,
    ];

    pub const fn is_redaction(self) -> bool {
        matches!(self, Self::Mosaic | Self::Blur)
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Rect => "矩形",
            Self::Ellipse => "椭圆",
            Self::Arrow => "箭头",
            Self::Line => "直线",
            Self::Pen => "画笔",
            Self::Highlighter => "荧光笔",
            Self::Text => "文字",
            Self::Counter => "序号",
            Self::Mosaic => "马赛克",
            Self::Blur => "模糊",
        }
    }
}

/// Three discrete size / thickness / intensity levels (Small=0, Medium=1, Large=2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SizeLevel {
    Small = 0,
    #[default]
    Medium = 1,
    Large = 2,
}

impl SizeLevel {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Small,
            1 => Self::Medium,
            _ => Self::Large,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RedactionMode {
    #[default]
    Rect,
    Brush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RedactionKind {
    Mosaic,
    Blur,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RedactionEffect {
    /// Pixel block side length in logical DIPs.
    Mosaic { block: f32 },
    /// Gaussian blur radius in logical DIPs.
    Blur { radius: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Line,
    Arrow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnnotationId(pub u64);

#[derive(Debug, Clone, PartialEq)]
pub enum AnnotationKind {
    Shape {
        kind: ShapeKind,
        start: PointF,
        end: PointF,
    },
    Pen {
        points: Vec<PointF>,
        highlighter: bool,
    },
    /// `origin` is the top-left corner of the text block in logical DIPs.
    Text {
        origin: PointF,
        text: String,
    },
    Counter {
        center: PointF,
        number: u32,
    },
    /// `points == None` represents a rectangular redaction; `Some(pts)` is a freehand brush stroke.
    Redaction {
        kind: RedactionKind,
        start: PointF,
        end: PointF,
        points: Option<Vec<PointF>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    pub id: AnnotationId,
    pub color: AnnotationColor,
    pub size: SizeLevel,
    /// Temporarily hidden while actively edited in an inline text box.
    pub hidden: bool,
    pub kind: AnnotationKind,
}

impl Annotation {
    pub fn new(id: AnnotationId, color: AnnotationColor, size: SizeLevel, kind: AnnotationKind) -> Self {
        Self {
            id,
            color,
            size,
            hidden: false,
            kind,
        }
    }

    pub const fn is_redaction(&self) -> bool {
        matches!(self.kind, AnnotationKind::Redaction { .. })
    }

    pub const fn line_width(&self) -> f32 {
        match self.kind {
            AnnotationKind::Pen {
                highlighter: true, ..
            } => HIGHLIGHTER_WIDTHS[self.size.index()],
            _ => STROKE_WIDTHS[self.size.index()],
        }
    }

    pub const fn brush_width(&self) -> f32 {
        REDACTION_BRUSH_WIDTHS[self.size.index()]
    }

    pub const fn font_size(&self) -> f32 {
        TEXT_SIZES[self.size.index()]
    }

    pub const fn counter_radius(&self) -> f32 {
        COUNTER_RADII[self.size.index()]
    }

    pub fn redaction_effect(&self) -> Option<RedactionEffect> {
        match self.kind {
            AnnotationKind::Redaction {
                kind: RedactionKind::Mosaic,
                ..
            } => Some(RedactionEffect::Mosaic {
                block: MOSAIC_BLOCKS[self.size.index()],
            }),
            AnnotationKind::Redaction {
                kind: RedactionKind::Blur,
                ..
            } => Some(RedactionEffect::Blur {
                radius: BLUR_RADII[self.size.index()],
            }),
            _ => None,
        }
    }

    /// Logical bounding box in canvas DIP coordinates.
    pub fn bounds(&self, text_rasterizer: &dyn TextRasterizer) -> RectF {
        let _ = text_rasterizer;
        todo!("Stage 2 minishot-canvas: implement Annotation::bounds")
    }

    /// Interactive resize handles (corners for rect/ellipse/rect-redaction, endpoints for line/arrow).
    pub fn handles(&self) -> Vec<PointF> {
        todo!("Stage 2 minishot-canvas: implement Annotation::handles")
    }

    /// Returns `true` if the drag was too small (accidental click) or text is empty.
    pub fn is_trivial(&self) -> bool {
        todo!("Stage 2 minishot-canvas: implement Annotation::is_trivial")
    }

    pub fn hit_test(&self, p: PointF, text_rasterizer: &dyn TextRasterizer) -> bool {
        let _ = (p, text_rasterizer);
        todo!("Stage 2 minishot-canvas: implement Annotation::hit_test")
    }

    pub fn move_by(&mut self, dx: f32, dy: f32) {
        let _ = (dx, dy);
        todo!("Stage 2 minishot-canvas: implement Annotation::move_by")
    }

    pub fn move_handle(&mut self, index: usize, to: PointF) {
        let _ = (index, to);
        todo!("Stage 2 minishot-canvas: implement Annotation::move_handle")
    }

    /// Applies Shift constraint: square/circle for Rect/Ellipse, 45° multiples for Line/Arrow.
    pub fn constrain_point(start: PointF, target: PointF, kind: ShapeKind) -> PointF {
        let _ = (start, target, kind);
        todo!("Stage 2 minishot-canvas: implement Annotation::constrain_point")
    }
}

/// Base screenshot image for a canvas, plus redaction patch generation.
#[derive(Debug, Clone)]
pub struct CanvasContent {
    image: RgbaImage,
    scale: f32,
}

impl CanvasContent {
    pub fn new(image: RgbaImage, scale: f32) -> Self {
        Self {
            image,
            scale: if scale > 0.0 { scale } else { 1.0 },
        }
    }

    pub fn image(&self) -> &RgbaImage {
        &self.image
    }

    pub const fn scale(&self) -> f32 {
        self.scale
    }

    pub fn logical_size(&self) -> SizeF {
        SizeF::new(
            self.image.width() as f32 / self.scale,
            self.image.height() as f32 / self.scale,
        )
    }

    /// Applies a mosaic or blur effect covering `logical_rect`, returning `(patch_image, actual_logical_rect)`.
    pub fn filtered_patch(
        &self,
        effect: RedactionEffect,
        logical_rect: RectF,
    ) -> Option<(RgbaImage, RectF)> {
        let _ = (effect, logical_rect);
        todo!("Stage 2 minishot-canvas: implement CanvasContent::filtered_patch")
    }
}
