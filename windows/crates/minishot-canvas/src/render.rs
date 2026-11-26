//! `tiny-skia` 2D vector renderer for final export compositing, interactive canvas preview,
//! fullscreen overlay (dim mask, selection handles, size badge, magnifier), and floating toolbar.

use minishot_core::{PointF, RectF, RectI, RgbaColor, RgbaImage};
use tiny_skia::{
    BlendMode, Color, ColorU8, FillRule, FilterQuality, LineCap, LineJoin, Paint, Path,
    PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, StrokeDash, Transform,
};

use crate::canvas_state::CanvasState;
use crate::model::{
    arrow_geometry, Annotation, AnnotationId, AnnotationKind, CanvasContent, RedactionMode,
    ShapeKind, Tool, HIGHLIGHTER_ALPHA, PALETTE,
};
use crate::overlay::{
    OverlayPhase, OverlayState, SelectionHandle, MAGNIFIER_CELLS, MAGNIFIER_ZOOM,
};
use crate::text::{TextRasterizer, TextStyle};
use crate::toolbar::{ToolbarAction, ToolbarItem, ToolbarItemKind, ToolbarLayout, ToolbarModel};

const SYSTEM_BLUE: RgbaColor = RgbaColor::rgb(0, 122, 255);
const ACCENT_BRIGHT: RgbaColor = RgbaColor::rgb(64, 169, 255);
const DONE_GREEN: RgbaColor = RgbaColor::rgb(52, 199, 89);

pub struct Renderer;

impl Renderer {
    /// Ordering rule: redactions always render first (bottom layer), followed by all other annotations.
    pub fn ordered(annotations: &[Annotation]) -> Vec<&Annotation> {
        annotations
            .iter()
            .filter(|a| a.is_redaction())
            .chain(annotations.iter().filter(|a| !a.is_redaction()))
            .collect()
    }

    /// Renders `content` + `annotations` at full physical pixel resolution for export/clipboard.
    pub fn render_final(
        content: &CanvasContent,
        annotations: &[Annotation],
        text: &dyn TextRasterizer,
    ) -> Option<RgbaImage> {
        let mut pixmap = rgba_to_pixmap(content.image())?;
        render_annotations_onto(
            &mut pixmap,
            PointF::new(0.0, 0.0),
            content,
            annotations,
            text,
        );
        pixmap_to_rgba(&pixmap)
    }

    /// Renders an interactive canvas (base image, annotations, selection handles, and optional
    /// dashed editing text outline) into `pixmap` at physical pixel offset `offset_px`.
    pub fn render_canvas_onto(
        pixmap: &mut Pixmap,
        offset_px: PointF,
        content: &CanvasContent,
        annotations: &[Annotation],
        selected_id: Option<AnnotationId>,
        editing_text_rect: Option<RectF>,
        text: &dyn TextRasterizer,
    ) {
        let ox = offset_px.x.round() as i32;
        let oy = offset_px.y.round() as i32;
        let img = content.image();
        let canvas_rect = RectI::new(ox, oy, img.width() as i32, img.height() as i32);
        let dst_bounds = RectI::new(0, 0, pixmap.width() as i32, pixmap.height() as i32);

        // Render the visible intersection of the canvas into a bounded sub-pixmap so redactions
        // and vector strokes clip cleanly to the canvas edges without allocating huge offscreen buffers.
        if let Some(vis) = canvas_rect.intersect(dst_bounds) {
            if let Some(mut sub) = Pixmap::new(vis.width as u32, vis.height as u32) {
                copy_rgba_slice_into_pixmap(
                    img,
                    (vis.x - ox) as u32,
                    (vis.y - oy) as u32,
                    &mut sub,
                );
                let sub_offset = PointF::new((ox - vis.x) as f32, (oy - vis.y) as f32);
                render_annotations_onto(&mut sub, sub_offset, content, annotations, text);
                let paint = PixmapPaint {
                    opacity: 1.0,
                    blend_mode: BlendMode::SourceOver,
                    quality: FilterQuality::Nearest,
                };
                pixmap.draw_pixmap(
                    vis.x,
                    vis.y,
                    sub.as_ref(),
                    &paint,
                    Transform::identity(),
                    None,
                );
            }
        }

        let scale = content.scale();
        let xf = Transform::from_row(scale, 0.0, 0.0, scale, offset_px.x, offset_px.y);

        // Active annotation selection handles / dashed bounding box (unclipped so border handles stay crisp).
        if let Some(sel_id) = selected_id {
            if let Some(ann) = annotations.iter().find(|a| a.id == sel_id && !a.hidden) {
                draw_annotation_selection(pixmap, ann, scale, xf, text);
            }
        }

        // Dual-contrast dashed border around active inline text editor.
        if let Some(edit_rect) = editing_text_rect {
            let r = edit_rect.inset(-4.0, -3.0);
            if let Some(path) = rect_path(r) {
                let mut stroke_w = Stroke {
                    width: 1.0,
                    dash: StrokeDash::new(vec![4.0, 3.0], 0.0),
                    ..Stroke::default()
                };
                let paint_w = solid_paint(RgbaColor::WHITE.with_alpha(0.9));
                pixmap.stroke_path(&path, &paint_w, &stroke_w, xf, None);

                stroke_w.dash = StrokeDash::new(vec![4.0, 3.0], 3.5);
                let paint_b = solid_paint(RgbaColor::BLACK.with_alpha(0.6));
                pixmap.stroke_path(&path, &paint_b, &stroke_w, xf, None);
            }
        }
    }

    /// Pre-bakes a monitor's static `(bright_bg, dimmed_bg)` premultiplied pixmap pair once when
    /// the overlay opens, eliminating per-frame full-screen premultiplication and dim-mask fills.
    pub fn build_overlay_backgrounds(frozen: &RgbaImage) -> Option<(Pixmap, Pixmap)> {
        let bright_bg = rgba_to_pixmap(frozen)?;
        let mut dimmed_bg = bright_bg.clone();
        let full_rect = RectF::new(
            0.0,
            0.0,
            dimmed_bg.width() as f32,
            dimmed_bg.height() as f32,
        );
        if let Some(path) = rect_path(full_rect) {
            let dim_paint = solid_paint(RgbaColor::BLACK.with_alpha(0.35));
            dimmed_bg.fill_path(
                &path,
                &dim_paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        Some((bright_bg, dimmed_bg))
    }

    /// Computes a conservative physical-pixel bounding box enclosing every dynamic element drawn
    /// on `monitor_index` (bright cutout, selection/hover border, resize handles, size badge,
    /// magnifier loupe, floating toolbar + shadow, and locked canvas + handles/text outline).
    /// Returns `None` when the monitor displays only the uniform dimmed background.
    pub fn compute_overlay_dynamic_bounds(
        overlay: &OverlayState,
        monitor_index: usize,
        text: &dyn TextRasterizer,
    ) -> Option<RectI> {
        let frozen = overlay.monitors().get(monitor_index)?;
        let scale = if frozen.info.scale > 0.0 {
            frozen.info.scale
        } else {
            1.0
        };
        let mon_w = frozen.image.width() as i32;
        let mon_h = frozen.image.height() as i32;
        let mon_bounds_px = RectI::new(0, 0, mon_w, mon_h);
        let mon_size = frozen.info.logical_size();
        let mon_bounds = RectF::new(0.0, 0.0, mon_size.width, mon_size.height);

        let mut acc: Option<RectI> = None;
        let mut include_px = |r: RectI| {
            if let Some(clamped) = r.intersect(mon_bounds_px) {
                acc = Some(match acc {
                    Some(prev) => prev.union(clamped),
                    None => clamped,
                });
            }
        };
        let logical_to_px = |r: RectF| -> RectI {
            RectI::from_ltrb(
                (r.min_x() * scale).floor() as i32,
                (r.min_y() * scale).floor() as i32,
                (r.max_x() * scale).ceil() as i32,
                (r.max_y() * scale).ceil() as i32,
            )
        };

        let (hole, _is_hover) = overlay_hole(overlay, monitor_index);
        if let Some(h) = hole {
            if let Some(h_px) = hole_pixel_rect(h, scale, mon_w, mon_h) {
                include_px(h_px.inset(-2, -2));
            }
            // Covers selection/hover border + 8 resize handles (8x8 + 1.5 stroke + AA).
            include_px(logical_to_px(h.inset(-8.0, -8.0)));
        }

        if overlay.active_monitor() == Some(monitor_index) {
            if let Some(sel) = overlay.selection() {
                // Generous conservative envelope covering `draw_size_badge` in both above-selection
                // and inside-top-left positions without triggering GDI calls during mouse moves.
                let badge_x0 = sel
                    .min_x()
                    .min(mon_bounds.max_x() - 244.0)
                    .max(mon_bounds.min_x());
                let badge_x1 = (sel.min_x() + 244.0).min(mon_bounds.max_x());
                let badge_y0 = (sel.min_y() - 44.0).max(mon_bounds.min_y());
                let badge_y1 = (sel.min_y() + 44.0).min(mon_bounds.max_y());
                include_px(logical_to_px(
                    RectF::new(
                        badge_x0,
                        badge_y0,
                        (badge_x1 - badge_x0).max(0.0),
                        (badge_y1 - badge_y0).max(0.0),
                    )
                    .inset(-2.0, -2.0),
                ));
            }

            if let Some(layout) = overlay.toolbar_layout() {
                // Covers card + 2 DIP drop shadow + 1 DIP border + AA.
                include_px(logical_to_px(
                    RectF::new(
                        layout.origin.x,
                        layout.origin.y,
                        layout.size.width,
                        layout.size.height,
                    )
                    .inset(-4.0, -4.0),
                ));
            }

            if matches!(overlay.phase(), OverlayPhase::Locked) {
                if let (Some(sel), Some(canvas)) = (overlay.selection(), overlay.canvas()) {
                    let img = canvas.content().image();
                    let canvas_rect = RectI::new(
                        (sel.x * scale).round() as i32,
                        (sel.y * scale).round() as i32,
                        img.width() as i32,
                        img.height() as i32,
                    );
                    include_px(canvas_rect.inset(-2, -2));

                    if let Some(sel_id) = canvas.selected() {
                        if let Some(ann) = canvas
                            .annotations()
                            .iter()
                            .find(|a| a.id == sel_id && !a.hidden)
                        {
                            include_px(logical_to_px(
                                ann.bounds_at_scale(text, canvas.content().scale())
                                    .offset(sel.x, sel.y)
                                    .inset(-8.0, -8.0),
                            ));
                        }
                    }
                    if let Some(edit_rect) = canvas.editing_text_rect(text) {
                        include_px(logical_to_px(
                            edit_rect.offset(sel.x, sel.y).inset(-8.0, -8.0),
                        ));
                    }
                }
            }
        }

        if overlay.shows_magnifier() {
            if let Some((mi, pt)) = overlay.mouse() {
                if mi == monitor_index {
                    // Covers 15x15 grid + 2 DIP outer frame + info footer + AA.
                    include_px(logical_to_px(
                        magnifier_rect_logical(pt, mon_bounds).inset(-4.0, -4.0),
                    ));
                }
            }
        }

        acc
    }

    /// Renders a single monitor's complete fullscreen overlay frame into `pixmap` (sized to
    /// `monitor.bounds_px`), including frozen screenshot, 35% dim mask, cutout, selection/hover
    /// border, 8 resize handles, locked canvas, `W × H` size pill, 15×15 @ 8× magnifier, and toolbar.
    pub fn render_overlay_monitor(
        pixmap: &mut Pixmap,
        overlay: &OverlayState,
        monitor_index: usize,
        text: &dyn TextRasterizer,
    ) {
        let Some(frozen) = overlay.monitors().get(monitor_index) else {
            return;
        };
        let scale = if frozen.info.scale > 0.0 {
            frozen.info.scale
        } else {
            1.0
        };
        let mon_w = pixmap.width() as i32;
        let mon_h = pixmap.height() as i32;
        let mon_size = frozen.info.logical_size();
        let mon_bounds = RectF::new(0.0, 0.0, mon_size.width, mon_size.height);

        // 1. Frozen desktop background.
        copy_rgba_slice_into_pixmap(&frozen.image, 0, 0, pixmap);

        // 2. Determine cutout hole (active selection or idle hovered window).
        let (hole, is_hover) = overlay_hole(overlay, monitor_index);
        let hole_px = hole.and_then(|h| hole_pixel_rect(h, scale, mon_w, mon_h));

        // 3. 35% translucent dim mask outside the pixel-aligned cutout hole so full-frame renders
        //    and dirty-rect incremental renders produce bit-identical pixels at every DPI.
        let dim_paint = solid_paint(RgbaColor::BLACK.with_alpha(0.35));
        let full_px = RectF::new(0.0, 0.0, mon_w as f32, mon_h as f32);
        if let Some(h_px) = hole_px {
            let mut pb = PathBuilder::new();
            if let Some(r) = to_skia_rect(full_px) {
                pb.push_rect(r);
            }
            if let Some(r) = Rect::from_xywh(
                h_px.x as f32,
                h_px.y as f32,
                h_px.width as f32,
                h_px.height as f32,
            ) {
                pb.push_rect(r);
            }
            if let Some(path) = pb.finish() {
                pixmap.fill_path(
                    &path,
                    &dim_paint,
                    FillRule::EvenOdd,
                    Transform::identity(),
                    None,
                );
            }
        } else if let Some(path) = rect_path(full_px) {
            pixmap.fill_path(
                &path,
                &dim_paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        draw_overlay_foreground(
            pixmap,
            overlay,
            monitor_index,
            frozen,
            mon_bounds,
            scale,
            hole,
            is_hover,
            text,
        );
    }

    /// Incrementally updates `pixmap` inside `dirty_px` (automatically expanded to include all
    /// current dynamic bounds so translucent shadows/borders never double-blend) using pre-baked
    /// `bright_bg` and `dimmed_bg` pixmaps. Returns the exact updated pixel rectangle to upload.
    #[allow(clippy::too_many_arguments)]
    pub fn render_overlay_monitor_dirty(
        pixmap: &mut Pixmap,
        bright_bg: &Pixmap,
        dimmed_bg: &Pixmap,
        dirty_px: RectI,
        overlay: &OverlayState,
        monitor_index: usize,
        text: &dyn TextRasterizer,
    ) -> RectI {
        let Some(frozen) = overlay.monitors().get(monitor_index) else {
            return RectI::default();
        };
        let mon_w = pixmap.width() as i32;
        let mon_h = pixmap.height() as i32;
        let mon_bounds_px = RectI::new(0, 0, mon_w, mon_h);

        let curr_dyn = Self::compute_overlay_dynamic_bounds(overlay, monitor_index, text);
        let expanded = match curr_dyn {
            Some(curr) => dirty_px.union(curr),
            None => dirty_px,
        };
        let Some(actual_dirty) = expanded.intersect(mon_bounds_px) else {
            return RectI::default();
        };

        let scale = if frozen.info.scale > 0.0 {
            frozen.info.scale
        } else {
            1.0
        };
        let mon_size = frozen.info.logical_size();
        let mon_bounds = RectF::new(0.0, 0.0, mon_size.width, mon_size.height);
        let (hole, is_hover) = overlay_hole(overlay, monitor_index);
        let hole_px = hole.and_then(|h| hole_pixel_rect(h, scale, mon_w, mon_h));

        // Restore background strictly inside `actual_dirty` in a single non-overlapping pass:
        // up to 4 dimmed strips around `hole_px ∩ actual_dirty`, plus the bright cutout itself.
        restore_overlay_background(pixmap, bright_bg, dimmed_bg, actual_dirty, hole_px);

        draw_overlay_foreground(
            pixmap,
            overlay,
            monitor_index,
            frozen,
            mon_bounds,
            scale,
            hole,
            is_hover,
            text,
        );

        actual_dirty
    }

    /// Renders the floating toolbar (background card, tool/action buttons, swatches, size dots,
    /// and rect/brush toggle) onto `pixmap` at display scale `scale`.
    pub fn render_toolbar_onto(
        pixmap: &mut Pixmap,
        layout: &ToolbarLayout,
        model: &ToolbarModel,
        scale: f32,
        text: &dyn TextRasterizer,
    ) {
        render_toolbar_internal(pixmap, layout, model, scale, text, true, true);
    }

    /// Renders the floating toolbar onto `pixmap`, dimming Undo/Redo icons according to live
    /// canvas history availability (`can_undo`, `can_redo`).
    pub fn render_toolbar_with_history(
        pixmap: &mut Pixmap,
        layout: &ToolbarLayout,
        model: &ToolbarModel,
        scale: f32,
        text: &dyn TextRasterizer,
        can_undo: bool,
        can_redo: bool,
    ) {
        render_toolbar_internal(pixmap, layout, model, scale, text, can_undo, can_redo);
    }
}

// ---------------------------------------------------------------------------
// Core annotation rendering helpers
// ---------------------------------------------------------------------------

fn render_annotations_onto(
    pixmap: &mut Pixmap,
    offset_px: PointF,
    content: &CanvasContent,
    annotations: &[Annotation],
    text: &dyn TextRasterizer,
) {
    let scale = content.scale();
    let xf = Transform::from_row(scale, 0.0, 0.0, scale, offset_px.x, offset_px.y);

    for ann in Renderer::ordered(annotations) {
        if ann.hidden {
            continue;
        }
        if ann.is_redaction() {
            draw_redaction(pixmap, offset_px, content, ann, text);
        } else {
            draw_non_redaction(pixmap, offset_px, scale, xf, ann, text);
        }
    }
}

fn draw_redaction(
    pixmap: &mut Pixmap,
    offset_px: PointF,
    content: &CanvasContent,
    ann: &Annotation,
    text: &dyn TextRasterizer,
) {
    let Some(effect) = ann.redaction_effect() else {
        return;
    };
    let bounds = ann.bounds(text);
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    let Some((patch_img, actual_logical)) = content.filtered_patch(effect, bounds) else {
        return;
    };
    let Some(mut patch_pm) = rgba_to_pixmap(&patch_img) else {
        return;
    };

    let scale = content.scale();
    let pw = patch_pm.width();
    let ph = patch_pm.height();

    // Build a patch-local alpha mask and apply `DestinationIn` so rectangular or freehand
    // brush redactions clip sharply with zero full-screen mask overhead.
    if let Some(mut mask_pm) = Pixmap::new(pw, ph) {
        let local_xf = Transform::from_row(
            scale,
            0.0,
            0.0,
            scale,
            -actual_logical.x * scale,
            -actual_logical.y * scale,
        );
        let white = solid_paint(RgbaColor::WHITE);

        if let AnnotationKind::Redaction {
            start, end, points, ..
        } = &ann.kind
        {
            if let Some(pts) = points {
                if pts.len() == 1 {
                    if let Some(circle) =
                        PathBuilder::from_circle(pts[0].x, pts[0].y, ann.brush_width() * 0.5)
                    {
                        mask_pm.fill_path(&circle, &white, FillRule::Winding, local_xf, None);
                    }
                } else if let Some(path) = polyline_path(pts) {
                    let stroke = Stroke {
                        width: ann.brush_width(),
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    mask_pm.stroke_path(&path, &white, &stroke, local_xf, None);
                }
            } else {
                let rect = RectF::from_points(*start, *end);
                if let Some(path) = rect_path(rect) {
                    mask_pm.fill_path(&path, &white, FillRule::Winding, local_xf, None);
                }
            }
        }

        let mask_paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: BlendMode::DestinationIn,
            quality: FilterQuality::Nearest,
        };
        patch_pm.draw_pixmap(
            0,
            0,
            mask_pm.as_ref(),
            &mask_paint,
            Transform::identity(),
            None,
        );
    }

    let dst_x = (offset_px.x + actual_logical.x * scale).round() as i32;
    let dst_y = (offset_px.y + actual_logical.y * scale).round() as i32;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Nearest,
    };
    pixmap.draw_pixmap(
        dst_x,
        dst_y,
        patch_pm.as_ref(),
        &paint,
        Transform::identity(),
        None,
    );
}

fn draw_non_redaction(
    pixmap: &mut Pixmap,
    offset_px: PointF,
    scale: f32,
    xf: Transform,
    ann: &Annotation,
    text: &dyn TextRasterizer,
) {
    match &ann.kind {
        AnnotationKind::Shape { kind, start, end } => {
            let paint = solid_paint(ann.color);
            let stroke = Stroke {
                width: ann.line_width(),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            match kind {
                ShapeKind::Rect => {
                    let r = RectF::from_points(*start, *end);
                    if let Some(path) = rect_path(r) {
                        pixmap.stroke_path(&path, &paint, &stroke, xf, None);
                    }
                }
                ShapeKind::Ellipse => {
                    let r = RectF::from_points(*start, *end);
                    if let Some(sk) = to_skia_rect(r) {
                        if let Some(path) = PathBuilder::from_oval(sk) {
                            pixmap.stroke_path(&path, &paint, &stroke, xf, None);
                        }
                    }
                }
                ShapeKind::Line => {
                    let mut pb = PathBuilder::new();
                    pb.move_to(start.x, start.y);
                    pb.line_to(end.x, end.y);
                    if let Some(path) = pb.finish() {
                        pixmap.stroke_path(&path, &paint, &stroke, xf, None);
                    }
                }
                ShapeKind::Arrow => {
                    if let Some((base, tri)) = arrow_geometry(*start, *end, ann.line_width()) {
                        let mut shaft = PathBuilder::new();
                        shaft.move_to(start.x, start.y);
                        shaft.line_to(base.x, base.y);
                        if let Some(path) = shaft.finish() {
                            pixmap.stroke_path(&path, &paint, &stroke, xf, None);
                        }
                        let mut head = PathBuilder::new();
                        head.move_to(tri[0].x, tri[0].y);
                        head.line_to(tri[1].x, tri[1].y);
                        head.line_to(tri[2].x, tri[2].y);
                        head.close();
                        if let Some(path) = head.finish() {
                            pixmap.fill_path(&path, &paint, FillRule::Winding, xf, None);
                        }
                    }
                }
            }
        }
        AnnotationKind::Pen {
            points,
            highlighter,
        } => {
            if points.is_empty() {
                return;
            }
            let mut paint = if *highlighter {
                let mut p = solid_paint(ann.color.with_alpha(HIGHLIGHTER_ALPHA));
                p.blend_mode = BlendMode::Multiply;
                p
            } else {
                solid_paint(ann.color)
            };
            paint.anti_alias = true;

            if points.len() == 1 {
                if let Some(circle) =
                    PathBuilder::from_circle(points[0].x, points[0].y, ann.line_width() * 0.5)
                {
                    pixmap.fill_path(&circle, &paint, FillRule::Winding, xf, None);
                }
            } else if let Some(path) = smooth_quad_path(points) {
                let stroke = Stroke {
                    width: ann.line_width(),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        AnnotationKind::Text { origin, text: body } => {
            if body.is_empty() {
                return;
            }
            let style = TextStyle::new(ann.font_size(), true, ann.color, scale);
            if let Some(glyphs) = text.rasterize(body, style) {
                let dst_x = (offset_px.x + origin.x * scale).round() as i32;
                let dst_y = (offset_px.y + origin.y * scale).round() as i32;
                blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
            }
        }
        AnnotationKind::Counter { center, number } => {
            let r = ann.counter_radius();
            if let Some(fill_circle) = PathBuilder::from_circle(center.x, center.y, r) {
                let fill_paint = solid_paint(ann.color);
                pixmap.fill_path(&fill_circle, &fill_paint, FillRule::Winding, xf, None);
            }
            if let Some(ring) = PathBuilder::from_circle(center.x, center.y, (r - 0.75).max(1.0)) {
                let ring_paint = solid_paint(RgbaColor::WHITE);
                let stroke = Stroke {
                    width: 1.5,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&ring, &ring_paint, &stroke, xf, None);
            }

            let fg = if ann.color.is_light() {
                RgbaColor::BLACK
            } else {
                RgbaColor::WHITE
            };
            let label = number.to_string();
            let style = TextStyle::new(r * 1.15, true, fg, scale);
            if let Some(glyphs) = text.rasterize(&label, style) {
                let cx_px = offset_px.x + center.x * scale;
                let cy_px = offset_px.y + center.y * scale;
                let dst_x = (cx_px - glyphs.image.width() as f32 * 0.5).round() as i32;
                let dst_y = (cy_px - glyphs.image.height() as f32 * 0.5).round() as i32;
                blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
            }
        }
        AnnotationKind::Redaction { .. } => {}
    }
}

fn overlay_hole(overlay: &OverlayState, monitor_index: usize) -> (Option<RectF>, bool) {
    if overlay.active_monitor() == Some(monitor_index) {
        (overlay.selection(), false)
    } else if matches!(overlay.phase(), OverlayPhase::Idle) {
        match overlay.hover() {
            Some((hi, rect)) if hi == monitor_index => (Some(rect), true),
            _ => (None, false),
        }
    } else {
        (None, false)
    }
}

fn hole_pixel_rect(hole: RectF, scale: f32, mon_w: i32, mon_h: i32) -> Option<RectI> {
    let left = (hole.min_x() * scale).round() as i32;
    let top = (hole.min_y() * scale).round() as i32;
    let right = (hole.max_x() * scale).round() as i32;
    let bottom = (hole.max_y() * scale).round() as i32;
    RectI::from_ltrb(left, top, right, bottom).intersect(RectI::new(0, 0, mon_w, mon_h))
}

fn copy_pixmap_subrect(src: &Pixmap, dst: &mut Pixmap, rect: RectI) {
    let bounds = RectI::new(
        0,
        0,
        src.width().min(dst.width()) as i32,
        src.height().min(dst.height()) as i32,
    );
    let Some(vis) = rect.intersect(bounds) else {
        return;
    };
    let src_stride = src.width() as usize;
    let dst_stride = dst.width() as usize;
    let src_data = src.data();
    let dst_data = dst.data_mut();
    let x0 = vis.x as usize;
    let row_bytes = (vis.width as usize) * 4;
    for y in vis.y..vis.bottom() {
        let s_off = ((y as usize) * src_stride + x0) * 4;
        let d_off = ((y as usize) * dst_stride + x0) * 4;
        dst_data[d_off..d_off + row_bytes].copy_from_slice(&src_data[s_off..s_off + row_bytes]);
    }
}

fn restore_overlay_background(
    pixmap: &mut Pixmap,
    bright_bg: &Pixmap,
    dimmed_bg: &Pixmap,
    dirty_px: RectI,
    hole_px: Option<RectI>,
) {
    let Some(h_vis) = hole_px.and_then(|h| h.intersect(dirty_px)) else {
        copy_pixmap_subrect(dimmed_bg, pixmap, dirty_px);
        return;
    };

    // Copy up to 4 non-overlapping dimmed strips surrounding `h_vis`, then copy `h_vis` once from
    // `bright_bg`, so no pixel inside `dirty_px` is written twice.
    if h_vis.y > dirty_px.y {
        copy_pixmap_subrect(
            dimmed_bg,
            pixmap,
            RectI::from_ltrb(dirty_px.x, dirty_px.y, dirty_px.right(), h_vis.y),
        );
    }
    if h_vis.bottom() < dirty_px.bottom() {
        copy_pixmap_subrect(
            dimmed_bg,
            pixmap,
            RectI::from_ltrb(
                dirty_px.x,
                h_vis.bottom(),
                dirty_px.right(),
                dirty_px.bottom(),
            ),
        );
    }
    if h_vis.x > dirty_px.x {
        copy_pixmap_subrect(
            dimmed_bg,
            pixmap,
            RectI::from_ltrb(dirty_px.x, h_vis.y, h_vis.x, h_vis.bottom()),
        );
    }
    if h_vis.right() < dirty_px.right() {
        copy_pixmap_subrect(
            dimmed_bg,
            pixmap,
            RectI::from_ltrb(h_vis.right(), h_vis.y, dirty_px.right(), h_vis.bottom()),
        );
    }
    copy_pixmap_subrect(bright_bg, pixmap, h_vis);
}

#[allow(clippy::too_many_arguments)]
fn draw_overlay_foreground(
    pixmap: &mut Pixmap,
    overlay: &OverlayState,
    monitor_index: usize,
    frozen: &crate::overlay::FrozenMonitor,
    mon_bounds: RectF,
    scale: f32,
    hole: Option<RectF>,
    is_hover: bool,
    text: &dyn TextRasterizer,
) {
    let xf = Transform::from_scale(scale, scale);

    // 4. Locked interactive annotation canvas inside selection.
    if matches!(overlay.phase(), OverlayPhase::Locked)
        && overlay.active_monitor() == Some(monitor_index)
    {
        if let (Some(sel), Some(canvas)) = (overlay.selection(), overlay.canvas()) {
            let offset_px = PointF::new(sel.x * scale, sel.y * scale);
            Renderer::render_canvas_onto(
                pixmap,
                offset_px,
                canvas.content(),
                canvas.annotations(),
                canvas.selected(),
                canvas.editing_text_rect(text),
                text,
            );
        }
    }

    // 5. Crisp selection or hover border.
    if let Some(h) = hole {
        let inset = if is_hover { 1.5 } else { -0.75 };
        let lw = if is_hover { 3.0 } else { 1.5 };
        if let Some(path) = rect_path(h.inset(inset, inset)) {
            let border_paint = solid_paint(SYSTEM_BLUE);
            let stroke = Stroke {
                width: lw,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &border_paint, &stroke, xf, None);
        }
    }

    // 6. 8 selection resize handles + `W × H` physical pixel size badge.
    if overlay.active_monitor() == Some(monitor_index) {
        if let Some(sel) = overlay.selection() {
            if overlay.shows_handles() {
                for handle in SelectionHandle::ALL {
                    draw_handle_box(pixmap, handle.point(sel), xf);
                }
            }
            draw_size_badge(pixmap, sel, mon_bounds, scale, text);
        }
    }

    // 7. 15x15 @ 8x pixel magnifier loupe.
    if overlay.shows_magnifier() {
        if let Some((mi, pt)) = overlay.mouse() {
            if mi == monitor_index {
                draw_magnifier(pixmap, pt, overlay, frozen, mon_bounds, scale, text);
            }
        }
    }

    // 8. Floating toolbar.
    if overlay.active_monitor() == Some(monitor_index) {
        if let Some(layout) = overlay.toolbar_layout() {
            let can_undo = overlay.canvas().is_some_and(CanvasState::can_undo);
            let can_redo = overlay.canvas().is_some_and(CanvasState::can_redo);
            render_toolbar_internal(
                pixmap,
                layout,
                overlay.toolbar_model(),
                scale,
                text,
                can_undo,
                can_redo,
            );
        }
    }
}

fn draw_annotation_selection(
    pixmap: &mut Pixmap,
    ann: &Annotation,
    scale: f32,
    xf: Transform,
    text: &dyn TextRasterizer,
) {
    let handles = ann.handles();
    if handles.is_empty() {
        let b = ann.bounds_at_scale(text, scale);
        if let Some(path) = rect_path(b) {
            let paint = solid_paint(SYSTEM_BLUE);
            let stroke = Stroke {
                width: 1.0,
                dash: StrokeDash::new(vec![4.0, 3.0], 0.0),
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, xf, None);
        }
    } else {
        for pt in handles {
            draw_handle_box(pixmap, pt, xf);
        }
    }
}

fn draw_handle_box(pixmap: &mut Pixmap, center: PointF, xf: Transform) {
    let r = RectF::new(center.x - 4.0, center.y - 4.0, 8.0, 8.0);
    if let Some(path) = rect_path(r) {
        let fill = solid_paint(RgbaColor::WHITE);
        let stroke_paint = solid_paint(SYSTEM_BLUE);
        let stroke = Stroke {
            width: 1.5,
            ..Stroke::default()
        };
        pixmap.fill_path(&path, &fill, FillRule::Winding, xf, None);
        pixmap.stroke_path(&path, &stroke_paint, &stroke, xf, None);
    }
}

// ---------------------------------------------------------------------------
// Overlay HUD: Size badge & Magnifier loupe
// ---------------------------------------------------------------------------

fn draw_size_badge(
    pixmap: &mut Pixmap,
    sel: RectF,
    mon_bounds: RectF,
    scale: f32,
    text: &dyn TextRasterizer,
) {
    let w_px = (sel.width * scale).round() as i32;
    let h_px = (sel.height * scale).round() as i32;
    let label = format!("{w_px} × {h_px}");
    let style = TextStyle::new(11.0, false, RgbaColor::WHITE, scale);
    let glyphs = text.rasterize(&label, style);

    let (box_w, box_h) = match &glyphs {
        Some(g) => (
            g.logical_size.width.ceil() + 10.0,
            g.logical_size.height.ceil() + 4.0,
        ),
        None => {
            let metrics = text.measure(&label, style);
            (
                metrics.width.ceil() + 10.0,
                metrics.height.max(metrics.line_height).ceil() + 4.0,
            )
        }
    };

    let mut x = sel.min_x();
    let mut y = sel.min_y() - box_h - 4.0;
    if y < mon_bounds.min_y() + 4.0 {
        x = sel.min_x() + 4.0;
        y = sel.min_y() + 4.0;
    }
    let max_x = (mon_bounds.max_x() - box_w - 4.0).max(mon_bounds.min_x() + 4.0);
    let max_y = (mon_bounds.max_y() - box_h - 4.0).max(mon_bounds.min_y() + 4.0);
    x = x.clamp(mon_bounds.min_x() + 4.0, max_x);
    y = y.clamp(mon_bounds.min_y() + 4.0, max_y);

    let xf = Transform::from_scale(scale, scale);
    let pill = RectF::new(x, y, box_w, box_h);
    if let Some(path) = rounded_rect_path(pill, 4.0) {
        let bg = solid_paint(RgbaColor::BLACK.with_alpha(0.75));
        pixmap.fill_path(&path, &bg, FillRule::Winding, xf, None);
    }

    if let Some(glyphs) = glyphs {
        let dst_x = ((x + 5.0) * scale).round() as i32;
        let dst_y = ((y + 2.0) * scale).round() as i32;
        blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
    }
}

fn magnifier_rect_logical(cursor_local: PointF, mon_bounds: RectF) -> RectF {
    let side = MAGNIFIER_CELLS as f32 * MAGNIFIER_ZOOM;
    let label_h = 40.0_f32;
    let total_h = side + label_h;

    // Default bottom-right of cursor, flipping left/up when approaching monitor edges.
    let mut x = cursor_local.x + 20.0;
    let mut y = cursor_local.y + 20.0;
    if x + side > mon_bounds.max_x() - 4.0 {
        x = cursor_local.x - 20.0 - side;
    }
    if y + total_h > mon_bounds.max_y() - 4.0 {
        y = cursor_local.y - 20.0 - total_h;
    }
    let max_x = (mon_bounds.max_x() - side - 4.0).max(mon_bounds.min_x() + 4.0);
    let max_y = (mon_bounds.max_y() - total_h - 4.0).max(mon_bounds.min_y() + 4.0);
    x = x.clamp(mon_bounds.min_x() + 4.0, max_x).round();
    y = y.clamp(mon_bounds.min_y() + 4.0, max_y).round();
    RectF::new(x, y, side, total_h)
}

fn draw_magnifier(
    pixmap: &mut Pixmap,
    cursor_local: PointF,
    overlay: &OverlayState,
    frozen: &crate::overlay::FrozenMonitor,
    mon_bounds: RectF,
    scale: f32,
    text: &dyn TextRasterizer,
) {
    let cells = MAGNIFIER_CELLS;
    let zoom = MAGNIFIER_ZOOM;
    let side = cells as f32 * zoom;
    let label_h = 40.0_f32;
    let mag_rect = magnifier_rect_logical(cursor_local, mon_bounds);
    let x = mag_rect.x;
    let y = mag_rect.y;

    let xf = Transform::from_scale(scale, scale);
    let grid_box = RectF::new(x, y, side, side);

    // 1 & 2. Render the 15x15 magnified pixel cells directly into `pixmap` (replacing 225
    //        individual PathBuilder/fill_path calls per frame with a single flat pixel loop).
    let center_px = (cursor_local.x * scale).floor() as i32;
    let center_py = (cursor_local.y * scale).floor() as i32;
    let half = cells / 2;

    let cell_count = cells as usize;
    let mut x_edges = [0i32; (MAGNIFIER_CELLS as usize) + 1];
    let mut y_edges = [0i32; (MAGNIFIER_CELLS as usize) + 1];
    for i in 0..=cell_count {
        x_edges[i] = ((x + i as f32 * zoom) * scale).round() as i32;
        y_edges[i] = ((y + i as f32 * zoom) * scale).round() as i32;
    }

    let pm_w = pixmap.width() as i32;
    let pm_h = pixmap.height() as i32;
    let pm_stride = pixmap.width() as usize;
    let pm_data = pixmap.data_mut();
    let img_w = frozen.image.width() as i32;
    let img_h = frozen.image.height() as i32;

    for row in 0..cells {
        let py0 = y_edges[row as usize].clamp(0, pm_h);
        let py1 = y_edges[row as usize + 1].clamp(0, pm_h);
        if py0 >= py1 {
            continue;
        }
        let sy = center_py - half + row;
        let sy_valid = sy >= 0 && sy < img_h;

        for col in 0..cells {
            let px0 = x_edges[col as usize].clamp(0, pm_w);
            let px1 = x_edges[col as usize + 1].clamp(0, pm_w);
            if px0 >= px1 {
                continue;
            }
            let sx = center_px - half + col;
            let pixel_bytes = if sy_valid && sx >= 0 && sx < img_w {
                if let Some(c) = frozen.image.pixel(sx as u32, sy as u32) {
                    if c.a == 255 {
                        [c.r, c.g, c.b, 255]
                    } else {
                        let pm = ColorU8::from_rgba(c.r, c.g, c.b, c.a).premultiply();
                        // Composite over opaque black backdrop so grid cells are always opaque.
                        [pm.red(), pm.green(), pm.blue(), 255]
                    }
                } else {
                    [0, 0, 0, 255]
                }
            } else {
                [0, 0, 0, 255]
            };

            let x_start = px0 as usize;
            let x_end = px1 as usize;
            for py in py0..py1 {
                let row_off = (py as usize) * pm_stride;
                for px in x_start..x_end {
                    let off = (row_off + px) * 4;
                    pm_data[off..off + 4].copy_from_slice(&pixel_bytes);
                }
            }
        }
    }

    // 3. Subtle pixel grid hairlines so individual cells are cleanly delineated.
    let grid_paint = solid_paint(RgbaColor::rgba(255, 255, 255, 28));
    let grid_stroke = Stroke {
        width: 0.5,
        ..Stroke::default()
    };
    let mut grid_pb = PathBuilder::new();
    for i in 1..cells {
        let off = i as f32 * zoom;
        grid_pb.move_to(x + off, y);
        grid_pb.line_to(x + off, y + side);
        grid_pb.move_to(x, y + off);
        grid_pb.line_to(x + side, y + off);
    }
    if let Some(path) = grid_pb.finish() {
        pixmap.stroke_path(&path, &grid_paint, &grid_stroke, xf, None);
    }

    // 4. Center crosshair bands + white highlight frame around center pixel.
    let band_paint = solid_paint(SYSTEM_BLUE.with_alpha(0.35));
    let mid_x = x + half as f32 * zoom;
    let mid_y = y + half as f32 * zoom;
    if let Some(hband) = rect_path(RectF::new(x, mid_y, side, zoom)) {
        pixmap.fill_path(&hband, &band_paint, FillRule::Winding, xf, None);
    }
    if let Some(vband) = rect_path(RectF::new(mid_x, y, zoom, side)) {
        pixmap.fill_path(&vband, &band_paint, FillRule::Winding, xf, None);
    }
    if let Some(center_box) = rect_path(RectF::new(mid_x, mid_y, zoom, zoom)) {
        let stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &center_box,
            &solid_paint(RgbaColor::WHITE),
            &stroke,
            xf,
            None,
        );
    }

    // 5. Outer 2px white frame around grid box.
    if let Some(border) = rect_path(grid_box) {
        let stroke = Stroke {
            width: 2.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &border,
            &solid_paint(RgbaColor::WHITE.with_alpha(0.9)),
            &stroke,
            xf,
            None,
        );
    }

    // 6. Info footer directly below grid box: physical (x, y), color swatch, #RRGGBB + copy hint.
    let label_box = RectF::new(x, y + side, side, label_h);
    if let Some(path) = rect_path(label_box) {
        pixmap.fill_path(
            &path,
            &solid_paint(RgbaColor::BLACK.with_alpha(0.8)),
            FillRule::Winding,
            xf,
            None,
        );
    }

    let (sample_color, hex_str) = if let Some(mag) = overlay.magnifier() {
        (mag.color, mag.hex.clone())
    } else if center_px >= 0 && center_py >= 0 {
        frozen
            .image
            .pixel(center_px as u32, center_py as u32)
            .map_or((RgbaColor::BLACK, "#000000".to_string()), |c| {
                (c, c.to_hex())
            })
    } else {
        (RgbaColor::BLACK, "#000000".to_string())
    };

    let coord_text = format!("{center_px}, {center_py}");
    let info_style = TextStyle::new(10.5, false, RgbaColor::WHITE, scale);
    if let Some(glyphs) = text.rasterize(&coord_text, info_style) {
        let dst_x = ((x + 6.0) * scale).round() as i32;
        let dst_y = ((y + side + 4.0) * scale).round() as i32;
        blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
    }

    // Color swatch square + `#RRGGBB  C` on line 2.
    let swatch = RectF::new(x + 6.0, y + side + 22.0, 10.0, 10.0);
    if let Some(path) = rounded_rect_path(swatch, 2.0) {
        pixmap.fill_path(
            &path,
            &solid_paint(sample_color),
            FillRule::Winding,
            xf,
            None,
        );
        let stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &path,
            &solid_paint(RgbaColor::WHITE.with_alpha(0.8)),
            &stroke,
            xf,
            None,
        );
    }

    let hex_line = format!("{hex_str}  C");
    if let Some(glyphs) = text.rasterize(&hex_line, info_style) {
        let dst_x = ((x + 20.0) * scale).round() as i32;
        let dst_y = ((y + side + 20.0) * scale).round() as i32;
        blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
    }
}

// ---------------------------------------------------------------------------
// Floating Toolbar rendering (dark-translucent card + crisp tiny-skia icons)
// ---------------------------------------------------------------------------

fn render_toolbar_internal(
    pixmap: &mut Pixmap,
    layout: &ToolbarLayout,
    model: &ToolbarModel,
    scale: f32,
    text: &dyn TextRasterizer,
    can_undo: bool,
    can_redo: bool,
) {
    let s = if scale > 0.0 { scale } else { 1.0 };
    let origin = layout.origin;
    let xf = Transform::from_row(s, 0.0, 0.0, s, origin.x * s, origin.y * s);
    let card = RectF::new(0.0, 0.0, layout.size.width, layout.size.height);

    // Subtle drop shadow.
    if let Some(shadow_path) = rounded_rect_path(card.offset(0.0, 2.0), 8.0) {
        pixmap.fill_path(
            &shadow_path,
            &solid_paint(RgbaColor::rgba(0, 0, 0, 72)),
            FillRule::Winding,
            xf,
            None,
        );
    }

    // Dark-translucent rounded card + subtle border.
    if let Some(card_path) = rounded_rect_path(card, 8.0) {
        pixmap.fill_path(
            &card_path,
            &solid_paint(RgbaColor::rgba(30, 32, 36, 238)),
            FillRule::Winding,
            xf,
            None,
        );
        let border_stroke = Stroke {
            width: 1.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(
            &card_path,
            &solid_paint(RgbaColor::rgba(255, 255, 255, 42)),
            &border_stroke,
            xf,
            None,
        );
    }

    // Subtle horizontal hairline divider between Row 1 and Row 2 when Row 2 is expanded.
    if layout.size.height > 45.0 {
        let mut pb = PathBuilder::new();
        pb.move_to(6.0, 36.0);
        pb.line_to(layout.size.width - 6.0, 36.0);
        if let Some(line) = pb.finish() {
            let stroke = Stroke {
                width: 0.75,
                ..Stroke::default()
            };
            pixmap.stroke_path(
                &line,
                &solid_paint(RgbaColor::rgba(255, 255, 255, 28)),
                &stroke,
                xf,
                None,
            );
        }
    }

    let _ = model;
    for item in &layout.items {
        draw_toolbar_item(pixmap, item, origin, s, xf, text, can_undo, can_redo);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_toolbar_item(
    pixmap: &mut Pixmap,
    item: &ToolbarItem,
    origin: PointF,
    scale: f32,
    xf: Transform,
    text: &dyn TextRasterizer,
    can_undo: bool,
    can_redo: bool,
) {
    let r = item.rect;
    let enabled_fg = RgbaColor::rgb(235, 238, 242);
    let disabled_fg = RgbaColor::rgba(235, 238, 242, 85);

    match item.kind {
        ToolbarItemKind::Separator => {
            let cx = r.mid_x();
            let mut pb = PathBuilder::new();
            pb.move_to(cx, r.min_y());
            pb.line_to(cx, r.max_y());
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: 1.0,
                    ..Stroke::default()
                };
                pixmap.stroke_path(
                    &path,
                    &solid_paint(RgbaColor::rgba(255, 255, 255, 45)),
                    &stroke,
                    xf,
                    None,
                );
            }
        }
        ToolbarItemKind::Tool(tool) => {
            if item.active {
                if let Some(bg) = rounded_rect_path(r, 5.0) {
                    pixmap.fill_path(
                        &bg,
                        &solid_paint(SYSTEM_BLUE.with_alpha(0.28)),
                        FillRule::Winding,
                        xf,
                        None,
                    );
                }
            }
            let fg = if item.active {
                ACCENT_BRIGHT
            } else {
                enabled_fg
            };
            draw_tool_icon(pixmap, tool, r, fg, xf);
        }
        ToolbarItemKind::Action(action) => {
            let enabled = match action {
                ToolbarAction::Undo => can_undo,
                ToolbarAction::Redo => can_redo,
                _ => true,
            };
            match action {
                ToolbarAction::StartScroll => {
                    if let Some(bg) = rounded_rect_path(r, 5.0) {
                        pixmap.fill_path(
                            &bg,
                            &solid_paint(SYSTEM_BLUE.with_alpha(0.25)),
                            FillRule::Winding,
                            xf,
                            None,
                        );
                    }
                    let icon_rect = RectF::new(r.x + 4.0, r.y, 22.0, r.height);
                    draw_action_icon(
                        pixmap,
                        ToolbarAction::LongCapture,
                        icon_rect,
                        ACCENT_BRIGHT,
                        xf,
                    );
                    let style = TextStyle::new(12.0, true, ACCENT_BRIGHT, scale);
                    if let Some(glyphs) = text.rasterize(item.label, style) {
                        let dst_x = ((origin.x + r.x + 26.0) * scale).round() as i32;
                        let dst_y = ((origin.y + r.mid_y()) * scale
                            - glyphs.image.height() as f32 * 0.5)
                            .round() as i32;
                        blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
                    }
                }
                ToolbarAction::Done => {
                    draw_action_icon(pixmap, action, r, DONE_GREEN, xf);
                }
                ToolbarAction::Cancel => {
                    draw_action_icon(pixmap, action, r, RgbaColor::rgb(255, 105, 97), xf);
                }
                _ => {
                    let fg = if enabled { enabled_fg } else { disabled_fg };
                    draw_action_icon(pixmap, action, r, fg, xf);
                }
            }
        }
        ToolbarItemKind::ColorSwatch(idx) => {
            let color = PALETTE[idx % PALETTE.len()];
            let cx = r.mid_x();
            let cy = r.mid_y();
            if let Some(dot) = PathBuilder::from_circle(cx, cy, 7.0) {
                pixmap.fill_path(&dot, &solid_paint(color), FillRule::Winding, xf, None);
                let stroke = Stroke {
                    width: 1.0,
                    ..Stroke::default()
                };
                pixmap.stroke_path(
                    &dot,
                    &solid_paint(RgbaColor::rgba(255, 255, 255, 80)),
                    &stroke,
                    xf,
                    None,
                );
            }
            if item.active {
                if let Some(ring) = PathBuilder::from_circle(cx, cy, 9.5) {
                    let stroke = Stroke {
                        width: 1.6,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&ring, &solid_paint(ACCENT_BRIGHT), &stroke, xf, None);
                }
            }
        }
        ToolbarItemKind::SizeDot(level) => {
            let diameter = [4.0_f32, 7.0, 11.0][level.index()];
            let color = if item.active {
                ACCENT_BRIGHT
            } else {
                RgbaColor::rgb(170, 176, 184)
            };
            if let Some(dot) = PathBuilder::from_circle(r.mid_x(), r.mid_y(), diameter * 0.5) {
                pixmap.fill_path(&dot, &solid_paint(color), FillRule::Winding, xf, None);
            }
        }
        ToolbarItemKind::RedactionModeBtn(mode) => {
            let bg_color = if item.active {
                SYSTEM_BLUE.with_alpha(0.32)
            } else {
                RgbaColor::rgba(255, 255, 255, 16)
            };
            if let Some(pill) = rounded_rect_path(r, 4.0) {
                pixmap.fill_path(&pill, &solid_paint(bg_color), FillRule::Winding, xf, None);
                if item.active {
                    let stroke = Stroke {
                        width: 1.0,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&pill, &solid_paint(ACCENT_BRIGHT), &stroke, xf, None);
                }
            }
            let fg = if item.active {
                ACCENT_BRIGHT
            } else {
                enabled_fg
            };
            // Mini icon on left + label text so mode is unmistakable in both GDI and fallback fonts.
            let mini = RectF::new(r.x + 3.0, r.y + 5.0, 10.0, 12.0);
            match mode {
                RedactionMode::Rect => {
                    if let Some(path) = rect_path(RectF::new(mini.x + 1.0, mini.y + 2.0, 8.0, 8.0))
                    {
                        let stroke = Stroke {
                            width: 1.3,
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&path, &solid_paint(fg), &stroke, xf, None);
                    }
                }
                RedactionMode::Brush => {
                    let mut pb = PathBuilder::new();
                    pb.move_to(mini.x + 1.0, mini.y + 9.0);
                    pb.quad_to(mini.x + 5.0, mini.y + 1.0, mini.x + 9.0, mini.y + 6.0);
                    if let Some(path) = pb.finish() {
                        let stroke = Stroke {
                            width: 1.8,
                            line_cap: LineCap::Round,
                            ..Stroke::default()
                        };
                        pixmap.stroke_path(&path, &solid_paint(fg), &stroke, xf, None);
                    }
                }
            }
            let style = TextStyle::new(10.5, item.active, fg, scale);
            if let Some(glyphs) = text.rasterize(item.label, style) {
                let dst_x = ((origin.x + r.x + 15.0) * scale).round() as i32;
                let dst_y = ((origin.y + r.mid_y()) * scale - glyphs.image.height() as f32 * 0.5)
                    .round() as i32;
                blit_rgba_over(pixmap, &glyphs.image, dst_x, dst_y);
            }
        }
    }
}

fn draw_tool_icon(pixmap: &mut Pixmap, tool: Tool, r: RectF, color: RgbaColor, xf: Transform) {
    let cx = r.mid_x();
    let cy = r.mid_y();
    let paint = solid_paint(color);
    let stroke = Stroke {
        width: 1.6,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    match tool {
        Tool::Rect => {
            if let Some(path) = rounded_rect_path(RectF::new(cx - 7.0, cy - 5.0, 14.0, 10.0), 1.5) {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        Tool::Ellipse => {
            if let Some(sk) = Rect::from_xywh(cx - 7.0, cy - 5.5, 14.0, 11.0) {
                if let Some(path) = PathBuilder::from_oval(sk) {
                    pixmap.stroke_path(&path, &paint, &stroke, xf, None);
                }
            }
        }
        Tool::Arrow => {
            let start = PointF::new(cx - 6.0, cy + 5.5);
            let end = PointF::new(cx + 6.0, cy - 5.5);
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x - 1.5, end.y + 1.5);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
            let mut head = PathBuilder::new();
            head.move_to(end.x, end.y);
            head.line_to(end.x - 6.0, end.y + 0.5);
            head.line_to(end.x - 0.5, end.y + 6.0);
            head.close();
            if let Some(path) = head.finish() {
                pixmap.fill_path(&path, &paint, FillRule::Winding, xf, None);
            }
        }
        Tool::Line => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 6.0, cy + 5.5);
            pb.line_to(cx + 6.0, cy - 5.5);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        Tool::Pen => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 6.5, cy + 4.5);
            pb.cubic_to(cx - 3.5, cy - 6.5, cx + 1.0, cy + 6.5, cx + 6.5, cy - 4.0);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        Tool::Highlighter => {
            // Angled chisel marker nib + highlight bar beneath.
            let mut nib = PathBuilder::new();
            nib.move_to(cx - 2.0, cy + 2.5);
            nib.line_to(cx + 4.5, cy - 6.0);
            nib.line_to(cx + 7.0, cy - 3.5);
            nib.line_to(cx + 0.5, cy + 4.5);
            nib.close();
            if let Some(path) = nib.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
            let mut bar = PathBuilder::new();
            bar.move_to(cx - 6.5, cy + 6.0);
            bar.line_to(cx + 4.0, cy + 6.0);
            if let Some(path) = bar.finish() {
                let thick = Stroke {
                    width: 2.6,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(
                    &path,
                    &solid_paint(color.with_alpha(0.65)),
                    &thick,
                    xf,
                    None,
                );
            }
        }
        Tool::Text => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.5, cy - 5.5);
            pb.line_to(cx + 5.5, cy - 5.5);
            pb.move_to(cx, cy - 5.5);
            pb.line_to(cx, cy + 6.0);
            pb.move_to(cx - 2.5, cy + 6.0);
            pb.line_to(cx + 2.5, cy + 6.0);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        Tool::Counter => {
            if let Some(circle) = PathBuilder::from_circle(cx, cy, 7.0) {
                pixmap.stroke_path(&circle, &paint, &stroke, xf, None);
            }
            let mut one = PathBuilder::new();
            one.move_to(cx - 1.8, cy - 2.5);
            one.line_to(cx + 0.4, cy - 4.0);
            one.line_to(cx + 0.4, cy + 3.8);
            one.move_to(cx - 2.0, cy + 3.8);
            one.line_to(cx + 2.5, cy + 3.8);
            if let Some(path) = one.finish() {
                let thin = Stroke {
                    width: 1.4,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &thin, xf, None);
            }
        }
        Tool::Mosaic => {
            let cell = 4.0_f32;
            let x0 = cx - 6.0;
            let y0 = cy - 6.0;
            for row in 0..3 {
                for col in 0..3 {
                    let sq = RectF::new(x0 + col as f32 * cell, y0 + row as f32 * cell, cell, cell);
                    if let Some(path) = rect_path(sq) {
                        let p = if (row + col) % 2 == 0 {
                            solid_paint(color)
                        } else {
                            solid_paint(color.with_alpha(0.25))
                        };
                        pixmap.fill_path(&path, &p, FillRule::Winding, xf, None);
                    }
                }
            }
            if let Some(frame) = rect_path(RectF::new(x0, y0, 12.0, 12.0)) {
                let thin = Stroke {
                    width: 1.0,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&frame, &paint, &thin, xf, None);
            }
        }
        Tool::Blur => {
            // Classic teardrop / droplet shape.
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 7.0);
            pb.cubic_to(cx + 5.5, cy - 0.5, cx + 6.5, cy + 6.5, cx, cy + 6.5);
            pb.cubic_to(cx - 6.5, cy + 6.5, cx - 5.5, cy - 0.5, cx, cy - 7.0);
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
    }
}

fn draw_action_icon(
    pixmap: &mut Pixmap,
    action: ToolbarAction,
    r: RectF,
    color: RgbaColor,
    xf: Transform,
) {
    let cx = r.mid_x();
    let cy = r.mid_y();
    let paint = solid_paint(color);
    let stroke = Stroke {
        width: 1.7,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    match action {
        ToolbarAction::Undo => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.5, cy - 1.5);
            pb.line_to(cx + 2.0, cy - 1.5);
            pb.cubic_to(cx + 6.5, cy - 1.5, cx + 6.5, cy + 5.0, cx + 1.5, cy + 5.0);
            pb.line_to(cx - 2.5, cy + 5.0);
            // Left arrowhead
            pb.move_to(cx - 2.5, cy - 4.8);
            pb.line_to(cx - 6.0, cy - 1.5);
            pb.line_to(cx - 2.5, cy + 1.8);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        ToolbarAction::Redo => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx + 5.5, cy - 1.5);
            pb.line_to(cx - 2.0, cy - 1.5);
            pb.cubic_to(cx - 6.5, cy - 1.5, cx - 6.5, cy + 5.0, cx - 1.5, cy + 5.0);
            pb.line_to(cx + 2.5, cy + 5.0);
            // Right arrowhead
            pb.move_to(cx + 2.5, cy - 4.8);
            pb.line_to(cx + 6.0, cy - 1.5);
            pb.line_to(cx + 2.5, cy + 1.8);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        ToolbarAction::LongCapture | ToolbarAction::StartScroll => {
            // Vertical scroll sheet + downward arrow.
            if let Some(doc) = rounded_rect_path(RectF::new(cx - 5.0, cy - 6.5, 10.0, 13.0), 2.0) {
                pixmap.stroke_path(&doc, &paint, &stroke, xf, None);
            }
            let mut arr = PathBuilder::new();
            arr.move_to(cx, cy - 3.5);
            arr.line_to(cx, cy + 3.5);
            arr.move_to(cx - 2.5, cy + 1.0);
            arr.line_to(cx, cy + 3.8);
            arr.line_to(cx + 2.5, cy + 1.0);
            if let Some(path) = arr.finish() {
                let thin = Stroke {
                    width: 1.4,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &thin, xf, None);
            }
        }
        ToolbarAction::Cancel => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.0, cy - 5.0);
            pb.line_to(cx + 5.0, cy + 5.0);
            pb.move_to(cx + 5.0, cy - 5.0);
            pb.line_to(cx - 5.0, cy + 5.0);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
        }
        ToolbarAction::Save => {
            // Crisp floppy disk / save icon.
            let mut body = PathBuilder::new();
            body.move_to(cx - 6.0, cy - 6.0);
            body.line_to(cx + 3.2, cy - 6.0);
            body.line_to(cx + 6.0, cy - 3.2);
            body.line_to(cx + 6.0, cy + 6.0);
            body.line_to(cx - 6.0, cy + 6.0);
            body.close();
            if let Some(path) = body.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, xf, None);
            }
            if let Some(shutter) = rect_path(RectF::new(cx - 3.2, cy - 6.0, 5.4, 3.6)) {
                let thin = Stroke {
                    width: 1.2,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&shutter, &paint, &thin, xf, None);
            }
            if let Some(label) = rect_path(RectF::new(cx - 3.2, cy + 1.2, 6.4, 4.8)) {
                let thin = Stroke {
                    width: 1.2,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&label, &paint, &thin, xf, None);
            }
        }
        ToolbarAction::Done => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.8, cy + 0.5);
            pb.line_to(cx - 1.5, cy + 5.0);
            pb.line_to(cx + 6.2, cy - 4.5);
            if let Some(path) = pb.finish() {
                let check_stroke = Stroke {
                    width: 2.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &check_stroke, xf, None);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pixel / Path utilities
// ---------------------------------------------------------------------------

fn solid_paint(c: RgbaColor) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(c.r, c.g, c.b, c.a));
    paint.anti_alias = true;
    paint
}

fn to_skia_rect(r: RectF) -> Option<Rect> {
    Rect::from_xywh(r.x, r.y, r.width, r.height)
}

fn rect_path(r: RectF) -> Option<Path> {
    to_skia_rect(r).map(PathBuilder::from_rect)
}

fn rounded_rect_path(r: RectF, radius: f32) -> Option<Path> {
    if r.width <= 0.0 || r.height <= 0.0 {
        return None;
    }
    let rad = radius.min(r.width * 0.5).min(r.height * 0.5).max(0.0);
    if rad <= 0.01 {
        return rect_path(r);
    }
    let k = rad * 0.552_284_8;
    let x0 = r.min_x();
    let y0 = r.min_y();
    let x1 = r.max_x();
    let y1 = r.max_y();

    let mut pb = PathBuilder::new();
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

fn polyline_path(points: &[PointF]) -> Option<Path> {
    let first = *points.first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.x, first.y);
    for &p in &points[1..] {
        pb.line_to(p.x, p.y);
    }
    pb.finish()
}

/// Quadratic midpoint-smoothed path matching macOS `PenAnnotation.path`.
fn smooth_quad_path(points: &[PointF]) -> Option<Path> {
    let first = *points.first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.x, first.y);
    if points.len() < 3 {
        for &p in &points[1..] {
            pb.line_to(p.x, p.y);
        }
        return pb.finish();
    }
    for i in 1..(points.len() - 1) {
        let mid_x = (points[i].x + points[i + 1].x) * 0.5;
        let mid_y = (points[i].y + points[i + 1].y) * 0.5;
        pb.quad_to(points[i].x, points[i].y, mid_x, mid_y);
    }
    let last = *points.last()?;
    pb.line_to(last.x, last.y);
    pb.finish()
}

fn rgba_to_pixmap(img: &RgbaImage) -> Option<Pixmap> {
    let mut pm = Pixmap::new(img.width(), img.height())?;
    copy_rgba_slice_into_pixmap(img, 0, 0, &mut pm);
    Some(pm)
}

/// Copies a rectangular slice starting at `(src_x, src_y)` of `img` directly into `dst`,
/// converting unpremultiplied RGBA8 to premultiplied RGBA8 with an opaque fast path.
fn copy_rgba_slice_into_pixmap(img: &RgbaImage, src_x: u32, src_y: u32, dst: &mut Pixmap) {
    let copy_w = dst.width().min(img.width().saturating_sub(src_x)) as usize;
    let copy_h = dst.height().min(img.height().saturating_sub(src_y)) as usize;
    if copy_w == 0 || copy_h == 0 {
        return;
    }
    let src_stride = img.width() as usize;
    let dst_stride = dst.width() as usize;
    let src_data = img.data();
    let dst_data = dst.data_mut();
    let row_bytes = copy_w * 4;

    for y in 0..copy_h {
        let s_off = (((src_y as usize) + y) * src_stride + (src_x as usize)) * 4;
        let d_off = (y * dst_stride) * 4;
        let s_row = &src_data[s_off..s_off + row_bytes];
        let d_row = &mut dst_data[d_off..d_off + row_bytes];
        for (s_px, d_px) in s_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(d_row.as_chunks_mut::<4>().0.iter_mut())
        {
            let a = s_px[3];
            if a == 255 {
                *d_px = *s_px;
            } else if a == 0 {
                *d_px = [0, 0, 0, 0];
            } else {
                let pm = ColorU8::from_rgba(s_px[0], s_px[1], s_px[2], a).premultiply();
                *d_px = [pm.red(), pm.green(), pm.blue(), pm.alpha()];
            }
        }
    }
}

fn pixmap_to_rgba(pixmap: &Pixmap) -> Option<RgbaImage> {
    let mut out = Vec::with_capacity((pixmap.width() as usize) * (pixmap.height() as usize) * 4);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        out.push(c.red());
        out.push(c.green());
        out.push(c.blue());
        out.push(c.alpha());
    }
    RgbaImage::new(pixmap.width(), pixmap.height(), out).ok()
}

fn blit_rgba_over(dst: &mut Pixmap, src: &RgbaImage, dst_x: i32, dst_y: i32) {
    if let Some(src_pm) = rgba_to_pixmap(src) {
        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: BlendMode::SourceOver,
            quality: FilterQuality::Nearest,
        };
        dst.draw_pixmap(
            dst_x,
            dst_y,
            src_pm.as_ref(),
            &paint,
            Transform::identity(),
            None,
        );
    }
}
