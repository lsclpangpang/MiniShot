//! Annotation data model, parity constants, and `CanvasContent` base image wrapper.

use minishot_core::{PointF, RectF, RectI, RgbaColor, RgbaImage, SizeF};

use crate::filters::{apply_blur_patch, apply_mosaic_patch};
use crate::text::{TextRasterizer, TextStyle};

/// Alias for annotation colors (straight sRGB RGBA8).
pub type AnnotationColor = RgbaColor;

/// 7-color palette matching macOS `Toolbar.palette`:
/// `[.systemRed, .systemOrange, .systemYellow, .systemGreen, .systemBlue, .black, .white]`.
pub const PALETTE: [AnnotationColor; 7] = [
    RgbaColor::rgb(255, 59, 48),   // Red
    RgbaColor::rgb(255, 149, 0),   // Orange
    RgbaColor::rgb(255, 204, 0),   // Yellow
    RgbaColor::rgb(52, 199, 89),   // Green
    RgbaColor::rgb(0, 122, 255),   // Blue
    RgbaColor::rgb(0, 0, 0),       // Black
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

/// Computes `(shaft_end, [tip, wing_left, wing_right])` for an arrow matching macOS `ShapeAnnotation.drawArrow`.
pub(crate) fn arrow_geometry(
    start: PointF,
    end: PointF,
    line_width: f32,
) -> Option<(PointF, [PointF; 3])> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let length = dx.hypot(dy);
    if length <= 0.5 {
        return None;
    }
    let angle = dy.atan2(dx);
    let head = (length * 0.6).min(12.0_f32.max(line_width * 4.5));
    let spread = std::f32::consts::PI / 7.0;
    let base = PointF::new(
        end.x - angle.cos() * head * spread.cos(),
        end.y - angle.sin() * head * spread.cos(),
    );
    let wing_a = PointF::new(
        end.x - head * (angle - spread).cos(),
        end.y - head * (angle - spread).sin(),
    );
    let wing_b = PointF::new(
        end.x - head * (angle + spread).cos(),
        end.y - head * (angle + spread).sin(),
    );
    Some((base, [end, wing_a, wing_b]))
}

fn dist_to_segment(p: PointF, a: PointF, b: PointF) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-8 {
        return p.distance_to(a);
    }
    let t = (((p.x - a.x) * abx + (p.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let proj = PointF::new(a.x + abx * t, a.y + aby * t);
    p.distance_to(proj)
}

fn point_in_triangle(p: PointF, a: PointF, b: PointF, c: PointF) -> bool {
    let sign = |p1: PointF, p2: PointF, p3: PointF| {
        (p1.x - p3.x) * (p2.y - p3.y) - (p2.x - p3.x) * (p1.y - p3.y)
    };
    let d1 = sign(p, a, b);
    let d2 = sign(p, b, c);
    let d3 = sign(p, c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn points_bbox(points: &[PointF]) -> Option<RectF> {
    let first = *points.first()?;
    let mut min_x = first.x;
    let mut max_x = first.x;
    let mut min_y = first.y;
    let mut max_y = first.y;
    for &p in &points[1..] {
        min_x = min_x.min(p.x);
        max_x = max_x.max(p.x);
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
    }
    Some(RectF::new(min_x, min_y, max_x - min_x, max_y - min_y))
}

fn eval_quad(p0: PointF, ctrl: PointF, p1: PointF, t: f32) -> PointF {
    let mt = 1.0 - t;
    PointF::new(
        mt * mt * p0.x + 2.0 * mt * t * ctrl.x + t * t * p1.x,
        mt * mt * p0.y + 2.0 * mt * t * ctrl.y + t * t * p1.y,
    )
}

fn hit_test_quad_stroke(points: &[PointF], p: PointF, tol: f32) -> bool {
    match points.len() {
        0 => false,
        1 => p.distance_to(points[0]) <= tol,
        2 => dist_to_segment(p, points[0], points[1]) <= tol,
        n => {
            let mut prev = points[0];
            for i in 1..(n - 1) {
                let mid = PointF::new(
                    (points[i].x + points[i + 1].x) * 0.5,
                    (points[i].y + points[i + 1].y) * 0.5,
                );
                let ctrl = points[i];
                let mut seg_start = prev;
                for step in 1..=6 {
                    let t = step as f32 / 6.0;
                    let seg_end = eval_quad(prev, ctrl, mid, t);
                    if dist_to_segment(p, seg_start, seg_end) <= tol {
                        return true;
                    }
                    seg_start = seg_end;
                }
                prev = mid;
            }
            dist_to_segment(p, prev, points[n - 1]) <= tol
        }
    }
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
    pub fn new(
        id: AnnotationId,
        color: AnnotationColor,
        size: SizeLevel,
        kind: AnnotationKind,
    ) -> Self {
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

    /// Logical bounding box in canvas DIP coordinates (measured at display scale `1.0`).
    pub fn bounds(&self, text_rasterizer: &dyn TextRasterizer) -> RectF {
        self.bounds_at_scale(text_rasterizer, 1.0)
    }

    /// Logical bounding box in canvas DIP coordinates measured at display scale `scale`.
    pub fn bounds_at_scale(&self, text_rasterizer: &dyn TextRasterizer, scale: f32) -> RectF {
        let safe_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        match &self.kind {
            AnnotationKind::Shape { start, end, .. } => {
                let lw = self.line_width();
                RectF::from_points(*start, *end).inset(-lw * 3.0, -lw * 3.0)
            }
            AnnotationKind::Pen { points, .. } => {
                let Some(bbox) = points_bbox(points) else {
                    return RectF::default();
                };
                let lw = self.line_width();
                bbox.inset(-lw, -lw)
            }
            AnnotationKind::Text { origin, text } => {
                let sample = if text.is_empty() { " " } else { text.as_str() };
                let style = TextStyle::new(self.font_size(), true, self.color, safe_scale);
                let metrics = text_rasterizer.measure(sample, style);
                let w = metrics.width.ceil().max(1.0);
                let h = metrics.height.max(metrics.line_height).ceil().max(1.0);
                RectF::new(origin.x, origin.y, w, h).inset(-3.0, -3.0)
            }
            AnnotationKind::Counter { center, .. } => {
                let r = self.counter_radius();
                RectF::new(center.x - r, center.y - r, r * 2.0, r * 2.0)
            }
            AnnotationKind::Redaction {
                start, end, points, ..
            } => {
                if let Some(pts) = points {
                    let Some(bbox) = points_bbox(pts) else {
                        return RectF::default();
                    };
                    let half = self.brush_width() * 0.5;
                    bbox.inset(-half, -half)
                } else {
                    RectF::from_points(*start, *end)
                }
            }
        }
    }

    /// Interactive resize handles (corners for rect/ellipse/rect-redaction, endpoints for line/arrow).
    pub fn handles(&self) -> Vec<PointF> {
        match &self.kind {
            AnnotationKind::Shape { kind, start, end } => match kind {
                ShapeKind::Line | ShapeKind::Arrow => vec![*start, *end],
                ShapeKind::Rect | ShapeKind::Ellipse => {
                    RectF::from_points(*start, *end).corners().to_vec()
                }
            },
            AnnotationKind::Redaction {
                start,
                end,
                points: None,
                ..
            } => RectF::from_points(*start, *end).corners().to_vec(),
            _ => Vec::new(),
        }
    }

    /// Returns `true` if the drag was too small (accidental click) or text is empty.
    pub fn is_trivial(&self) -> bool {
        match &self.kind {
            AnnotationKind::Shape { kind, start, end } => match kind {
                ShapeKind::Line | ShapeKind::Arrow => start.distance_to(*end) < 4.0,
                ShapeKind::Rect | ShapeKind::Ellipse => {
                    let r = RectF::from_points(*start, *end);
                    r.width < 3.0 || r.height < 3.0
                }
            },
            AnnotationKind::Pen { .. } | AnnotationKind::Counter { .. } => false,
            AnnotationKind::Text { text, .. } => text.is_empty(),
            AnnotationKind::Redaction {
                start, end, points, ..
            } => {
                if points.is_some() {
                    false
                } else {
                    let r = RectF::from_points(*start, *end);
                    r.width < 3.0 || r.height < 3.0
                }
            }
        }
    }

    pub fn hit_test(&self, p: PointF, text_rasterizer: &dyn TextRasterizer) -> bool {
        self.hit_test_at_scale(p, text_rasterizer, 1.0)
    }

    pub fn hit_test_at_scale(
        &self,
        p: PointF,
        text_rasterizer: &dyn TextRasterizer,
        scale: f32,
    ) -> bool {
        match &self.kind {
            AnnotationKind::Shape { kind, start, end } => {
                let tol = (self.line_width() + 10.0) * 0.5;
                match kind {
                    ShapeKind::Rect => {
                        let c = RectF::from_points(*start, *end).corners();
                        dist_to_segment(p, c[0], c[1]) <= tol
                            || dist_to_segment(p, c[1], c[2]) <= tol
                            || dist_to_segment(p, c[2], c[3]) <= tol
                            || dist_to_segment(p, c[3], c[0]) <= tol
                    }
                    ShapeKind::Ellipse => {
                        let r = RectF::from_points(*start, *end);
                        let cx = r.mid_x();
                        let cy = r.mid_y();
                        let rx = r.width * 0.5;
                        let ry = r.height * 0.5;
                        if rx < 1e-3 && ry < 1e-3 {
                            return p.distance_to(PointF::new(cx, cy)) <= tol;
                        }
                        if rx < 1e-3 {
                            return dist_to_segment(
                                p,
                                PointF::new(cx, r.min_y()),
                                PointF::new(cx, r.max_y()),
                            ) <= tol;
                        }
                        if ry < 1e-3 {
                            return dist_to_segment(
                                p,
                                PointF::new(r.min_x(), cy),
                                PointF::new(r.max_x(), cy),
                            ) <= tol;
                        }
                        let dx = p.x - cx;
                        let dy = p.y - cy;
                        let outer_x = rx + tol;
                        let outer_y = ry + tol;
                        let in_outer = (dx / outer_x) * (dx / outer_x)
                            + (dy / outer_y) * (dy / outer_y)
                            <= 1.0;
                        if !in_outer {
                            return false;
                        }
                        if rx > tol && ry > tol {
                            let inner_x = rx - tol;
                            let inner_y = ry - tol;
                            (dx / inner_x) * (dx / inner_x) + (dy / inner_y) * (dy / inner_y) >= 1.0
                        } else {
                            true
                        }
                    }
                    ShapeKind::Line => dist_to_segment(p, *start, *end) <= tol,
                    ShapeKind::Arrow => {
                        if dist_to_segment(p, *start, *end) <= tol {
                            return true;
                        }
                        if let Some((_, tri)) = arrow_geometry(*start, *end, self.line_width()) {
                            return point_in_triangle(p, tri[0], tri[1], tri[2]);
                        }
                        false
                    }
                }
            }
            AnnotationKind::Pen { points, .. } => {
                let tol = (self.line_width() + 8.0) * 0.5;
                hit_test_quad_stroke(points, p, tol)
            }
            AnnotationKind::Text { .. } => self.bounds_at_scale(text_rasterizer, scale).contains(p),
            AnnotationKind::Counter { center, .. } => {
                p.distance_to(*center) <= self.counter_radius() + 3.0
            }
            AnnotationKind::Redaction {
                start, end, points, ..
            } => {
                if let Some(pts) = points {
                    let tol = self.brush_width() * 0.5;
                    match pts.len() {
                        0 => false,
                        1 => p.distance_to(pts[0]) <= tol,
                        _ => pts
                            .windows(2)
                            .any(|w| dist_to_segment(p, w[0], w[1]) <= tol),
                    }
                } else {
                    RectF::from_points(*start, *end).contains(p)
                }
            }
        }
    }

    pub fn move_by(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            AnnotationKind::Shape { start, end, .. } => {
                *start = start.offset(dx, dy);
                *end = end.offset(dx, dy);
            }
            AnnotationKind::Pen { points, .. } => {
                for pt in points {
                    *pt = pt.offset(dx, dy);
                }
            }
            AnnotationKind::Text { origin, .. } => {
                *origin = origin.offset(dx, dy);
            }
            AnnotationKind::Counter { center, .. } => {
                *center = center.offset(dx, dy);
            }
            AnnotationKind::Redaction {
                start, end, points, ..
            } => {
                *start = start.offset(dx, dy);
                *end = end.offset(dx, dy);
                if let Some(pts) = points {
                    for pt in pts {
                        *pt = pt.offset(dx, dy);
                    }
                }
            }
        }
    }

    pub fn move_handle(&mut self, index: usize, to: PointF) {
        match &mut self.kind {
            AnnotationKind::Shape { kind, start, end } => match kind {
                ShapeKind::Line | ShapeKind::Arrow => {
                    if index == 0 {
                        *start = to;
                    } else {
                        *end = to;
                    }
                }
                ShapeKind::Rect | ShapeKind::Ellipse => {
                    let corners = RectF::from_points(*start, *end).corners();
                    *start = corners[(index + 2) % 4];
                    *end = to;
                }
            },
            AnnotationKind::Redaction {
                start,
                end,
                points: None,
                ..
            } => {
                let corners = RectF::from_points(*start, *end).corners();
                *start = corners[(index + 2) % 4];
                *end = to;
            }
            _ => {}
        }
    }

    /// Applies Shift constraint: square/circle for Rect/Ellipse, 45° multiples for Line/Arrow.
    pub fn constrain_point(start: PointF, target: PointF, kind: ShapeKind) -> PointF {
        let dx = target.x - start.x;
        let dy = target.y - start.y;
        match kind {
            ShapeKind::Rect | ShapeKind::Ellipse => {
                let side = dx.abs().max(dy.abs());
                PointF::new(
                    start.x + if dx < 0.0 { -side } else { side },
                    start.y + if dy < 0.0 { -side } else { side },
                )
            }
            ShapeKind::Line | ShapeKind::Arrow => {
                let step = std::f32::consts::FRAC_PI_4;
                let angle = (dy.atan2(dx) / step).round() * step;
                let length = dx.hypot(dy);
                PointF::new(
                    start.x + angle.cos() * length,
                    start.y + angle.sin() * length,
                )
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PatchCacheKey {
    kind: u8,
    param_bits: u32,
    rect_px: (i32, i32, i32, i32),
}

const MAX_REDACTION_PATCH_CACHE: usize = 64;

/// Base screenshot image for a canvas, plus cached redaction patch generation.
#[derive(Debug)]
pub struct CanvasContent {
    image: RgbaImage,
    scale: f32,
    patch_cache: std::cell::RefCell<std::collections::HashMap<PatchCacheKey, (RgbaImage, RectF)>>,
}

impl Clone for CanvasContent {
    fn clone(&self) -> Self {
        Self::new(self.image.clone(), self.scale)
    }
}

impl CanvasContent {
    pub fn new(image: RgbaImage, scale: f32) -> Self {
        Self {
            image,
            scale: if scale > 0.0 { scale } else { 1.0 },
            patch_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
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
    /// Results are cached by `(effect, clamped_pixel_rect)` so dragging/scrolling avoids redundant filtering.
    pub fn filtered_patch(
        &self,
        effect: RedactionEffect,
        logical_rect: RectF,
    ) -> Option<(RgbaImage, RectF)> {
        let size = self.logical_size();
        let canvas_bounds = RectF::new(0.0, 0.0, size.width, size.height);
        let r = logical_rect.intersect(canvas_bounds)?;

        let px_f = RectF::new(
            r.x * self.scale,
            r.y * self.scale,
            r.width * self.scale,
            r.height * self.scale,
        );
        let img_bounds = RectI::new(0, 0, self.image.width() as i32, self.image.height() as i32);
        let clamped = px_f.integral().intersect(img_bounds)?;

        let key = match effect {
            RedactionEffect::Mosaic { block } => PatchCacheKey {
                kind: 0,
                param_bits: (block * self.scale).to_bits(),
                rect_px: (clamped.x, clamped.y, clamped.width, clamped.height),
            },
            RedactionEffect::Blur { radius } => PatchCacheKey {
                kind: 1,
                param_bits: (radius * self.scale).to_bits(),
                rect_px: (clamped.x, clamped.y, clamped.width, clamped.height),
            },
        };

        if let Ok(cache) = self.patch_cache.try_borrow() {
            if let Some(hit) = cache.get(&key) {
                return Some(hit.clone());
            }
        }

        let patch = match effect {
            RedactionEffect::Mosaic { block } => {
                apply_mosaic_patch(&self.image, clamped, block * self.scale)?
            }
            RedactionEffect::Blur { radius } => {
                apply_blur_patch(&self.image, clamped, radius * self.scale)?
            }
        };

        let actual_logical = RectF::new(
            clamped.x as f32 / self.scale,
            clamped.y as f32 / self.scale,
            clamped.width as f32 / self.scale,
            clamped.height as f32 / self.scale,
        );
        let entry = (patch, actual_logical);
        if let Ok(mut cache) = self.patch_cache.try_borrow_mut() {
            if cache.len() >= MAX_REDACTION_PATCH_CACHE {
                cache.clear();
            }
            cache.insert(key, entry.clone());
        }
        Some(entry)
    }
}
