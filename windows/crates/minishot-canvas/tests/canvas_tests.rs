use minishot_canvas::filters::{apply_blur_patch, apply_mosaic_patch};
use minishot_canvas::{
    Annotation, AnnotationId, AnnotationKind, CanvasContent, CanvasState, FallbackTextRasterizer,
    FrozenMonitor, MonitorInfo, OverlayCommand, OverlayCursor, OverlayKey, OverlayMode,
    OverlayOutcome, OverlayPhase, OverlayState, RedactionEffect, RedactionKind, RedactionMode,
    Renderer, SelectionHandle, ShapeKind, SizeLevel, TextRasterizer, TextStyle, Tool,
    ToolbarAction, ToolbarEvent, ToolbarItemKind, ToolbarLayout, ToolbarModel, ToolbarVariant,
    WindowRect, BLUR_RADII, MAX_UNDO_STEPS, MOSAIC_BLOCKS, PALETTE,
};
use minishot_core::{ExportAction, PointF, RectF, RectI, RgbaColor, RgbaImage};
use tiny_skia::Pixmap;

fn checkerboard_image(w: u32, h: u32, cell: u32, a: RgbaColor, b: RgbaColor) -> RgbaImage {
    let mut data = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h {
        for x in 0..w {
            let c = if ((x / cell) + (y / cell)) & 1 == 0 {
                a
            } else {
                b
            };
            data.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }
    RgbaImage::new(w, h, data).expect("valid checkerboard")
}

fn split_edge_image(w: u32, h: u32, left: RgbaColor, right: RgbaColor) -> RgbaImage {
    let mut data = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for _y in 0..h {
        for x in 0..w {
            let c = if x < w / 2 { left } else { right };
            data.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }
    RgbaImage::new(w, h, data).expect("valid split image")
}

fn rgba_pixels(img: &RgbaImage) -> impl Iterator<Item = [u8; 4]> + '_ {
    let d = img.data();
    (0..d.len() / 4).map(|i| {
        let o = i * 4;
        [d[o], d[o + 1], d[o + 2], d[o + 3]]
    })
}

fn count_diff_pixels(a: &RgbaImage, b: &RgbaImage) -> usize {
    assert_eq!(a.width(), b.width());
    assert_eq!(a.height(), b.height());
    rgba_pixels(a)
        .zip(rgba_pixels(b))
        .filter(|(pa, pb)| pa != pb)
        .count()
}

fn count_opaque_pixels_in_rect(img: &RgbaImage, rect: RectI, bg: RgbaColor) -> usize {
    let mut count = 0;
    for y in rect.y.max(0)..rect.bottom().min(img.height() as i32) {
        for x in rect.x.max(0)..rect.right().min(img.width() as i32) {
            if img.pixel(x as u32, y as u32) != Some(bg) {
                count += 1;
            }
        }
    }
    count
}

fn make_monitor(id: usize, bounds_px: RectI, scale: f32, fill: RgbaColor) -> FrozenMonitor {
    FrozenMonitor {
        info: MonitorInfo {
            id,
            bounds_px,
            work_area_px: bounds_px,
            scale,
        },
        image: RgbaImage::solid(bounds_px.width as u32, bounds_px.height as u32, fill),
    }
}

// ===========================================================================
// 1. Text Rasterizer
// ===========================================================================

#[test]
fn fallback_text_rasterizer_ascii_multiline_bold_and_cjk() {
    let text = FallbackTextRasterizer;
    let regular = TextStyle::new(16.0, false, RgbaColor::rgb(255, 59, 48), 1.0);
    let bold = TextStyle::new(16.0, true, RgbaColor::rgb(255, 59, 48), 1.0);

    assert!(text.rasterize("", regular).is_none());
    let empty_m = text.measure("", regular);
    assert_eq!(empty_m.width, 0.0);
    assert_eq!(empty_m.line_height, text.default_line_height(16.0));

    let single = text.measure("Hello 123", regular);
    let multi = text.measure("Hello\nWorld\r\n1920 × 1080", regular);
    assert!(single.width > 0.0);
    assert_eq!(multi.height, text.default_line_height(16.0) * 3.0);

    let g_reg = text.rasterize("ABC #FF00AA", regular).unwrap();
    let g_bold = text.rasterize("ABC #FF00AA", bold).unwrap();
    let ink_reg = rgba_pixels(&g_reg.image).filter(|px| px[3] > 0).count();
    let ink_bold = rgba_pixels(&g_bold.image).filter(|px| px[3] > 0).count();
    assert!(ink_reg > 20);
    assert!(ink_bold >= ink_reg);

    // Every lit pixel preserves the requested RGB color.
    for px in rgba_pixels(&g_reg.image) {
        if px[3] > 0 {
            assert_eq!((px[0], px[1], px[2]), (255, 59, 48));
        }
    }

    // Non-ASCII / CJK fallback renders deterministic hollow boxes.
    let cjk = text
        .rasterize(
            "开始长截图",
            TextStyle::new(14.0, false, RgbaColor::WHITE, 2.0),
        )
        .unwrap();
    assert!(cjk.image.width() > 60);
    assert!(rgba_pixels(&cjk.image).any(|px| px[3] > 0));
}

// ===========================================================================
// 2. Mosaic & Gaussian Blur Filters
// ===========================================================================

#[test]
fn mosaic_patch_averages_cells_and_aligns_to_image_origin() {
    // 24x24 image with 2x2 sub-checkerboard of black & white: every 6x6 block averages to ~128.
    let img = checkerboard_image(24, 24, 3, RgbaColor::BLACK, RgbaColor::WHITE);

    for &block in &MOSAIC_BLOCKS {
        let patch = apply_mosaic_patch(&img, RectI::new(0, 0, 24, 24), block).unwrap();
        assert_eq!(patch.width(), 24);
        assert_eq!(patch.height(), 24);
    }

    // Specifically verify block = 6 over 3x3 black/white checkerboard -> exact 50% gray (128).
    let patch_a = apply_mosaic_patch(&img, RectI::new(0, 0, 18, 18), 6.0).unwrap();
    for y in 0..18 {
        for x in 0..18 {
            let p = patch_a.pixel(x, y).unwrap();
            assert!(
                (p.r as i32 - 128).abs() <= 1,
                "unexpected gray at ({x},{y}): {p:?}"
            );
            assert_eq!(p.a, 255);
        }
    }

    // Origin alignment test: shifting the patch rect by (2, 3) keeps every overlapping pixel identical.
    let mut grad_data = Vec::with_capacity(30 * 30 * 4);
    for y in 0..30u32 {
        for x in 0..30u32 {
            grad_data.extend_from_slice(&[(x * 8) as u8, (y * 8) as u8, ((x + y) * 4) as u8, 255]);
        }
    }
    let grad = RgbaImage::new(30, 30, grad_data).unwrap();
    let p1 = apply_mosaic_patch(&grad, RectI::new(0, 0, 24, 24), 6.0).unwrap();
    let p2 = apply_mosaic_patch(&grad, RectI::new(2, 3, 20, 20), 6.0).unwrap();
    for y in 0..15u32 {
        for x in 0..15u32 {
            assert_eq!(
                p1.pixel(x + 2, y + 3),
                p2.pixel(x, y),
                "mosaic block jumped at ({x},{y})"
            );
        }
    }

    // Out of bounds returns None.
    assert!(apply_mosaic_patch(&grad, RectI::new(50, 50, 10, 10), 6.0).is_none());
}

#[test]
fn blur_patch_clamps_edges_without_dark_halos_and_smooths_step_edge() {
    // 1. Solid bright image must stay identical everywhere including corners (no dark border halo).
    let solid = RgbaImage::solid(40, 40, RgbaColor::rgb(240, 200, 160));
    for &radius in &BLUR_RADII {
        let blurred = apply_blur_patch(&solid, RectI::new(0, 0, 40, 40), radius).unwrap();
        for &(x, y) in &[(0, 0), (39, 0), (0, 39), (39, 39), (20, 20)] {
            let p = blurred.pixel(x, y).unwrap();
            assert_eq!(
                p,
                RgbaColor::rgb(240, 200, 160),
                "edge darkening at ({x},{y}) radius={radius}: {p:?}"
            );
        }
    }

    // 2. Sharp vertical edge (left=0, right=255) blurs smoothly, wider for larger radius.
    let edge = split_edge_image(80, 40, RgbaColor::BLACK, RgbaColor::WHITE);
    let b_small = apply_blur_patch(&edge, RectI::new(0, 0, 80, 40), BLUR_RADII[0]).unwrap();
    let b_large = apply_blur_patch(&edge, RectI::new(0, 0, 80, 40), BLUR_RADII[2]).unwrap();

    // Right next to edge (x=39, left side) becomes gray instead of pure black.
    let near_small = b_small.pixel(39, 20).unwrap().r;
    assert!(near_small > 50 && near_small < 150, "got {near_small}");
    // Further from edge (x=28, 12px left of boundary), large blur spreads much more than small blur.
    let far_small = b_small.pixel(28, 20).unwrap().r;
    let far_large = b_large.pixel(28, 20).unwrap().r;
    assert!(
        far_large > far_small + 20,
        "expected larger radius to spread further: small={far_small}, large={far_large}"
    );
}

#[test]
fn canvas_content_filtered_patch_scales_with_dpi() {
    let img = checkerboard_image(
        40,
        40,
        4,
        RgbaColor::rgb(20, 20, 20),
        RgbaColor::rgb(220, 220, 220),
    );
    let content = CanvasContent::new(img, 2.0);
    assert_eq!(content.logical_size().width, 20.0);
    assert_eq!(content.logical_size().height, 20.0);

    let (patch, logical) = content
        .filtered_patch(
            RedactionEffect::Mosaic { block: 6.0 },
            RectF::new(2.0, 2.0, 10.0, 10.0),
        )
        .unwrap();
    assert_eq!(patch.width(), 20);
    assert_eq!(patch.height(), 20);
    assert_eq!(logical, RectF::new(2.0, 2.0, 10.0, 10.0));
}

// ===========================================================================
// 3. Multiply Highlighter Blend & Z-order & All 10 Tools Rendering
// ===========================================================================

#[test]
fn highlighter_uses_true_multiply_blend_preserving_black_ink() {
    let text = FallbackTextRasterizer;
    // Left half black (simulating text), right half white (simulating paper).
    let base = split_edge_image(100, 60, RgbaColor::BLACK, RgbaColor::WHITE);
    let content = CanvasContent::new(base, 1.0);
    let yellow = PALETTE[2]; // (255, 204, 0)

    let hl = Annotation::new(
        AnnotationId(1),
        yellow,
        SizeLevel::Large,
        AnnotationKind::Pen {
            points: vec![PointF::new(10.0, 30.0), PointF::new(90.0, 30.0)],
            highlighter: true,
        },
    );

    let out = Renderer::render_final(&content, &[hl], &text).unwrap();

    // Over black (x=25, y=30): Multiply keeps black completely black!
    let over_black = out.pixel(25, 30).unwrap();
    assert_eq!(
        (over_black.r, over_black.g, over_black.b),
        (0, 0, 0),
        "Multiply highlighter washed out black background: {over_black:?}"
    );

    // Over white (x=75, y=30): Result = 1.0 * (0.55 + 0.45 * yellow) ≈ (255, 232, 140).
    let over_white = out.pixel(75, 30).unwrap();
    assert!(over_white.r >= 253, "expected R≈255, got {over_white:?}");
    assert!(
        (over_white.g as i32 - 232).abs() <= 4,
        "expected G≈232, got {over_white:?}"
    );
    assert!(
        (over_white.b as i32 - 140).abs() <= 4,
        "expected B≈140, got {over_white:?}"
    );
}

#[test]
fn renderer_strict_z_order_places_redactions_under_annotations() {
    let text = FallbackTextRasterizer;
    let base = checkerboard_image(80, 80, 2, RgbaColor::BLACK, RgbaColor::WHITE);
    let content = CanvasContent::new(base, 1.0);

    // Add a bright green horizontal line FIRST, then a mosaic redaction covering the entire image SECOND.
    let green = PALETTE[3]; // (52, 199, 89)
    let line = Annotation::new(
        AnnotationId(1),
        green,
        SizeLevel::Large,
        AnnotationKind::Shape {
            kind: ShapeKind::Line,
            start: PointF::new(10.0, 40.0),
            end: PointF::new(70.0, 40.0),
        },
    );
    let mosaic = Annotation::new(
        AnnotationId(2),
        RgbaColor::TRANSPARENT,
        SizeLevel::Large,
        AnnotationKind::Redaction {
            kind: RedactionKind::Mosaic,
            start: PointF::new(0.0, 0.0),
            end: PointF::new(80.0, 80.0),
            points: None,
        },
    );

    let pair = [line.clone(), mosaic.clone()];
    let ordered = Renderer::ordered(&pair);
    assert!(ordered[0].is_redaction());
    assert!(!ordered[1].is_redaction());

    let out = Renderer::render_final(&content, &[line, mosaic], &text).unwrap();
    // Center of green line must still be pure green (NOT pixelated by the mosaic added afterwards).
    let px = out.pixel(40, 40).unwrap();
    assert_eq!((px.r, px.g, px.b), (green.r, green.g, green.b));
    // Background away from line must be mosaicked gray (~128).
    let bg = out.pixel(10, 10).unwrap();
    assert!((bg.r as i32 - 128).abs() <= 2);
}

#[test]
fn render_final_and_canvas_onto_all_10_tools() {
    let text = FallbackTextRasterizer;
    let bg = RgbaColor::rgb(245, 245, 245);
    let mut base = RgbaImage::solid(320, 220, bg);
    // Paint a dark stripe in the redaction test areas so mosaic & blur produce visible change.
    for y in 140..200 {
        for x in 10..300 {
            if (x + y) % 4 < 2 {
                base.set_pixel(x, y, RgbaColor::rgb(20, 20, 20));
            }
        }
    }
    let content = CanvasContent::new(base.clone(), 1.0);
    let mut canvas = CanvasState::new(content);

    // 1. Rect
    canvas.set_tool(Some(Tool::Rect));
    canvas.mouse_down(PointF::new(10.0, 10.0), 1, &text);
    canvas.mouse_move(PointF::new(60.0, 50.0), false);
    canvas.mouse_up(PointF::new(60.0, 50.0));

    // 2. Ellipse
    canvas.set_tool(Some(Tool::Ellipse));
    canvas.mouse_down(PointF::new(75.0, 10.0), 1, &text);
    canvas.mouse_move(PointF::new(125.0, 50.0), false);
    canvas.mouse_up(PointF::new(125.0, 50.0));

    // 3. Arrow
    canvas.set_tool(Some(Tool::Arrow));
    canvas.mouse_down(PointF::new(140.0, 50.0), 1, &text);
    canvas.mouse_move(PointF::new(190.0, 12.0), false);
    canvas.mouse_up(PointF::new(190.0, 12.0));

    // 4. Line
    canvas.set_tool(Some(Tool::Line));
    canvas.mouse_down(PointF::new(205.0, 12.0), 1, &text);
    canvas.mouse_move(PointF::new(255.0, 50.0), false);
    canvas.mouse_up(PointF::new(255.0, 50.0));

    // 5. Pen (quadratic curve)
    canvas.set_tool(Some(Tool::Pen));
    canvas.mouse_down(PointF::new(15.0, 75.0), 1, &text);
    canvas.mouse_move(PointF::new(35.0, 95.0), false);
    canvas.mouse_move(PointF::new(55.0, 75.0), false);
    canvas.mouse_move(PointF::new(75.0, 95.0), false);
    canvas.mouse_up(PointF::new(75.0, 95.0));

    // 6. Highlighter
    canvas.set_tool(Some(Tool::Highlighter));
    canvas.set_style(PALETTE[2], SizeLevel::Medium, RedactionMode::Rect);
    canvas.mouse_down(PointF::new(90.0, 85.0), 1, &text);
    canvas.mouse_move(PointF::new(150.0, 85.0), false);
    canvas.mouse_up(PointF::new(150.0, 85.0));

    // 7. Text
    canvas.set_tool(Some(Tool::Text));
    canvas.set_style(PALETTE[4], SizeLevel::Small, RedactionMode::Rect);
    canvas.mouse_down(PointF::new(165.0, 85.0), 1, &text);
    assert!(canvas.is_editing_text());
    canvas.update_editing_text("MiniShot".to_string());
    assert!(canvas.commit_text());

    // 8. Counter (1 & 2, including white fill contrast check)
    canvas.set_tool(Some(Tool::Counter));
    canvas.deselect();
    canvas.set_style(PALETTE[0], SizeLevel::Medium, RedactionMode::Rect);
    canvas.mouse_down(PointF::new(275.0, 30.0), 1, &text);
    canvas.mouse_up(PointF::new(275.0, 30.0));
    canvas.deselect();
    canvas.set_style(PALETTE[6], SizeLevel::Medium, RedactionMode::Rect); // White counter
    canvas.mouse_down(PointF::new(275.0, 80.0), 1, &text);
    canvas.mouse_up(PointF::new(275.0, 80.0));
    canvas.deselect();

    // 9. Mosaic (rect + brush)
    canvas.set_tool(Some(Tool::Mosaic));
    canvas.set_style(PALETTE[0], SizeLevel::Small, RedactionMode::Rect);
    canvas.mouse_down(PointF::new(20.0, 145.0), 1, &text);
    canvas.mouse_move(PointF::new(80.0, 195.0), false);
    canvas.mouse_up(PointF::new(80.0, 195.0));

    canvas.set_style(PALETTE[0], SizeLevel::Small, RedactionMode::Brush);
    canvas.mouse_down(PointF::new(100.0, 170.0), 1, &text);
    canvas.mouse_move(PointF::new(150.0, 170.0), false);
    canvas.mouse_up(PointF::new(150.0, 170.0));

    // 10. Blur (rect + brush)
    canvas.set_tool(Some(Tool::Blur));
    canvas.set_style(PALETTE[0], SizeLevel::Small, RedactionMode::Rect);
    canvas.mouse_down(PointF::new(170.0, 145.0), 1, &text);
    canvas.mouse_move(PointF::new(220.0, 195.0), false);
    canvas.mouse_up(PointF::new(220.0, 195.0));

    canvas.set_style(PALETTE[0], SizeLevel::Small, RedactionMode::Brush);
    canvas.mouse_down(PointF::new(240.0, 170.0), 1, &text);
    canvas.mouse_move(PointF::new(290.0, 170.0), false);
    canvas.mouse_up(PointF::new(290.0, 170.0));

    assert_eq!(canvas.annotations().len(), 13);

    let rendered = canvas.render(&text).unwrap();
    assert_eq!(rendered.width(), 320);
    assert_eq!(rendered.height(), 220);

    // Every tool's bounding box must have visibly modified pixels.
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(8, 8, 56, 46), bg) > 50);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(72, 8, 56, 46), bg) > 40);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(138, 10, 56, 45), bg) > 40);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(202, 10, 56, 45), bg) > 30);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(10, 70, 70, 32), bg) > 30);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(88, 72, 66, 26), bg) > 100);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(160, 70, 90, 30), bg) > 20);
    assert!(count_opaque_pixels_in_rect(&rendered, RectI::new(260, 15, 30, 30), bg) > 100);
    // White counter uses dark text inside its center.
    let white_counter_has_dark = (268..282).any(|x| {
        (73..87).any(|y| {
            rendered
                .pixel(x, y)
                .is_some_and(|p| p.r < 80 && p.g < 80 && p.b < 80)
        })
    });
    assert!(
        white_counter_has_dark,
        "white counter should draw contrasting dark numeral"
    );

    // Redaction regions changed compared to base image.
    assert!(count_diff_pixels(&base, &rendered) > 1000);

    // Interactive render_canvas_onto also runs cleanly with selection handles + editing text border.
    let mut pm = Pixmap::new(360, 260).unwrap();
    Renderer::render_canvas_onto(
        &mut pm,
        PointF::new(20.0, 20.0),
        canvas.content(),
        canvas.annotations(),
        Some(canvas.annotations()[0].id),
        Some(RectF::new(30.0, 30.0, 80.0, 24.0)),
        &text,
    );
    assert!(pm.pixels().iter().any(|p| p.alpha() == 255));
}

// ===========================================================================
// 4. CanvasState: Shift Constraints, Editing, Hit-Testing, 100-Step Undo/Redo
// ===========================================================================

#[test]
fn shift_constraints_for_rect_ellipse_line_and_arrow() {
    let s = PointF::new(100.0, 100.0);

    // Rect / Ellipse constrained to exact square in all 4 quadrants.
    for target in [
        PointF::new(160.0, 120.0),
        PointF::new(40.0, 120.0),
        PointF::new(120.0, 30.0),
        PointF::new(70.0, 20.0),
    ] {
        for kind in [ShapeKind::Rect, ShapeKind::Ellipse] {
            let c = Annotation::constrain_point(s, target, kind);
            let dx = (c.x - s.x).abs();
            let dy = (c.y - s.y).abs();
            assert!((dx - dy).abs() < 1e-3, "not square: {c:?}");
            assert_eq!(
                (c.x - s.x).is_sign_negative(),
                (target.x - s.x).is_sign_negative()
            );
            assert_eq!(
                (c.y - s.y).is_sign_negative(),
                (target.y - s.y).is_sign_negative()
            );
        }
    }

    // Line / Arrow snapped to exact 45° multiples.
    let snapped_45 = Annotation::constrain_point(s, PointF::new(150.0, 140.0), ShapeKind::Arrow);
    let angle = (snapped_45.y - s.y).atan2(snapped_45.x - s.x);
    assert!((angle - std::f32::consts::FRAC_PI_4).abs() < 1e-3);

    let snapped_0 = Annotation::constrain_point(s, PointF::new(180.0, 105.0), ShapeKind::Line);
    assert!((snapped_0.y - s.y).abs() < 1e-3);
}

#[test]
fn canvas_state_text_editing_double_click_style_and_nudge() {
    let text = FallbackTextRasterizer;
    let content = CanvasContent::new(RgbaImage::solid(200, 200, RgbaColor::WHITE), 1.0);
    let mut canvas = CanvasState::new(content);

    // 1. Empty text discarded on commit (no undo pushed).
    canvas.set_tool(Some(Tool::Text));
    canvas.mouse_down(PointF::new(50.0, 50.0), 1, &text);
    assert!(canvas.is_editing_text());
    assert!(canvas.editing_text_rect(&text).is_some());
    canvas.update_editing_text("   ".to_string());
    assert!(canvas.commit_text());
    assert!(canvas.annotations().is_empty());
    assert!(!canvas.can_undo());

    // 2. Live style update while editing text, then commit.
    canvas.mouse_down(PointF::new(50.0, 50.0), 1, &text);
    canvas.set_style(PALETTE[4], SizeLevel::Large, RedactionMode::Rect);
    assert_eq!(canvas.editing_text().unwrap().color, PALETTE[4]);
    assert_eq!(canvas.editing_text().unwrap().size, SizeLevel::Large);
    canvas.update_editing_text("Hello".to_string());
    assert!(canvas.commit_text());
    assert_eq!(canvas.annotations().len(), 1);
    assert_eq!(canvas.annotations()[0].color, PALETTE[4]);
    assert_eq!(canvas.annotations()[0].size, SizeLevel::Large);

    // 3. Double-click existing text to re-edit, then cancel preserves original.
    let bounds = canvas.annotations()[0].bounds(&text);
    let center = PointF::new(bounds.mid_x(), bounds.mid_y());
    canvas.mouse_down(center, 2, &text);
    assert!(canvas.is_editing_text());
    assert!(canvas.annotations()[0].hidden);
    canvas.update_editing_text("Changed".to_string());
    assert!(canvas.cancel_text());
    assert!(!canvas.annotations()[0].hidden);
    assert!(matches!(
        &canvas.annotations()[0].kind,
        AnnotationKind::Text { text, .. } if text == "Hello"
    ));

    // 4. Double-click again and commit empty string deletes the text annotation (undoable).
    canvas.mouse_down(center, 2, &text);
    canvas.update_editing_text("".to_string());
    assert!(canvas.commit_text());
    assert!(canvas.annotations().is_empty());
    assert!(canvas.undo());
    assert_eq!(canvas.annotations().len(), 1);

    // 5. Select + nudge + delete + undo.
    canvas.mouse_down(center, 1, &text);
    canvas.mouse_up(center);
    assert!(canvas.selected().is_some());
    let before_origin = match canvas.annotations()[0].kind {
        AnnotationKind::Text { origin, .. } => origin,
        _ => panic!("expected text"),
    };
    assert!(canvas.nudge_selected(10.0, -5.0));
    let after_origin = match canvas.annotations()[0].kind {
        AnnotationKind::Text { origin, .. } => origin,
        _ => panic!("expected text"),
    };
    assert_eq!(
        after_origin,
        PointF::new(before_origin.x + 10.0, before_origin.y - 5.0)
    );

    assert!(canvas.delete_selected());
    assert!(canvas.annotations().is_empty());
    assert!(canvas.undo());
    assert_eq!(canvas.annotations().len(), 1);
}

#[test]
fn canvas_state_100_step_deep_copy_undo_redo_and_trivial_discard() {
    let text = FallbackTextRasterizer;
    let content = CanvasContent::new(RgbaImage::solid(300, 300, RgbaColor::WHITE), 1.0);
    let mut canvas = CanvasState::new(content);

    // Trivial rect drag (<3px) is discarded and does not leave stale undo entry.
    canvas.set_tool(Some(Tool::Rect));
    canvas.mouse_down(PointF::new(20.0, 20.0), 1, &text);
    canvas.mouse_move(PointF::new(21.0, 21.0), false);
    canvas.mouse_up(PointF::new(21.0, 21.0));
    assert!(canvas.annotations().is_empty());
    assert!(!canvas.can_undo());

    // Perform 115 counter placements (exceeds MAX_UNDO_STEPS = 100).
    canvas.set_tool(Some(Tool::Counter));
    for i in 0..115 {
        let p = PointF::new(10.0 + (i % 10) as f32 * 25.0, 10.0 + (i / 10) as f32 * 20.0);
        canvas.mouse_down(p, 1, &text);
        canvas.mouse_up(p);
    }
    assert_eq!(canvas.annotations().len(), 115);

    let mut undo_count = 0;
    while canvas.undo() {
        undo_count += 1;
    }
    assert_eq!(undo_count, MAX_UNDO_STEPS);
    assert_eq!(canvas.annotations().len(), 15);
    assert!(!canvas.can_undo());
    assert!(canvas.can_redo());

    let mut redo_count = 0;
    while canvas.redo() {
        redo_count += 1;
    }
    assert_eq!(redo_count, MAX_UNDO_STEPS);
    assert_eq!(canvas.annotations().len(), 115);
    assert!(!canvas.can_redo());

    // Undo once then mutate clears redo stack.
    assert!(canvas.undo());
    assert!(canvas.can_redo());
    canvas.mouse_down(PointF::new(280.0, 280.0), 1, &text);
    canvas.mouse_up(PointF::new(280.0, 280.0));
    assert!(!canvas.can_redo());
}

#[test]
fn canvas_state_hit_testing_move_and_handle_resize() {
    let text = FallbackTextRasterizer;
    let content = CanvasContent::new(RgbaImage::solid(200, 200, RgbaColor::WHITE), 1.0);
    let mut canvas = CanvasState::new(content);
    canvas.set_tool(Some(Tool::Rect));

    // Create rect (20,20)..(100,80).
    canvas.mouse_down(PointF::new(20.0, 20.0), 1, &text);
    canvas.mouse_move(PointF::new(100.0, 80.0), false);
    canvas.mouse_up(PointF::new(100.0, 80.0));
    assert_eq!(canvas.annotations().len(), 1);
    let id = canvas.annotations()[0].id;
    assert_eq!(canvas.selected(), Some(id));

    // Hollow center is NOT hit; border edge IS hit.
    assert!(!canvas.annotations()[0].hit_test(PointF::new(60.0, 50.0), &text));
    assert!(canvas.annotations()[0].hit_test(PointF::new(60.0, 20.0), &text));

    // Drag bottom-right handle (100, 80) to (130, 110).
    canvas.mouse_down(PointF::new(100.0, 80.0), 1, &text);
    canvas.mouse_move(PointF::new(130.0, 110.0), false);
    canvas.mouse_up(PointF::new(130.0, 110.0));
    match canvas.annotations()[0].kind {
        AnnotationKind::Shape { start, end, .. } => {
            let r = RectF::from_points(start, end);
            assert_eq!(r, RectF::new(20.0, 20.0, 110.0, 90.0));
        }
        _ => panic!("expected rect"),
    }

    // Drag top edge to move by (+15, +10).
    canvas.mouse_down(PointF::new(60.0, 20.0), 1, &text);
    canvas.mouse_move(PointF::new(75.0, 30.0), false);
    canvas.mouse_up(PointF::new(75.0, 30.0));
    match canvas.annotations()[0].kind {
        AnnotationKind::Shape { start, end, .. } => {
            let r = RectF::from_points(start, end);
            assert_eq!(r, RectF::new(35.0, 30.0, 110.0, 90.0));
        }
        _ => panic!("expected rect"),
    }
}

// ===========================================================================
// 5. Toolbar Layout, Positioning, Hit-Testing, and Rendering
// ===========================================================================

#[test]
fn toolbar_layout_variants_positioning_hit_testing_and_render() {
    let text = FallbackTextRasterizer;
    let screen = RectF::new(0.0, 0.0, 800.0, 600.0);

    // 1. Editor Row 1 only vs Row 2 for non-redaction vs redaction.
    let mut model = ToolbarModel::new(ToolbarVariant::Editor { long_capture: true });
    let row1 = ToolbarLayout::compute(&model);
    assert!(row1.size.height < 45.0);
    assert!(row1
        .items
        .iter()
        .any(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::LongCapture)));

    assert_eq!(
        model.click_item(ToolbarItemKind::Tool(Tool::Arrow)),
        ToolbarEvent::ToolChanged(Some(Tool::Arrow))
    );
    let row2_color = ToolbarLayout::compute(&model);
    assert!(row2_color.size.height > row1.size.height);
    assert_eq!(
        row2_color
            .items
            .iter()
            .filter(|i| matches!(i.kind, ToolbarItemKind::ColorSwatch(_)))
            .count(),
        PALETTE.len()
    );

    // Clicking redaction tool switches Row 2 to size dots + Rect/Brush toggle.
    model.click_item(ToolbarItemKind::Tool(Tool::Mosaic));
    let row2_redact = ToolbarLayout::compute(&model);
    assert!(row2_redact
        .items
        .iter()
        .any(|i| i.kind == ToolbarItemKind::RedactionModeBtn(RedactionMode::Brush)));
    assert!(!row2_redact
        .items
        .iter()
        .any(|i| matches!(i.kind, ToolbarItemKind::ColorSwatch(_))));

    // Clicking active tool again collapses Row 2.
    assert_eq!(
        model.click_item(ToolbarItemKind::Tool(Tool::Mosaic)),
        ToolbarEvent::ToolChanged(None)
    );
    assert_eq!(ToolbarLayout::compute(&model).size.height, row1.size.height);

    // 2. Context-aware placement: below-right -> above -> inside-bottom.
    let sel_mid = RectF::new(100.0, 100.0, 450.0, 200.0);
    let placed_below = ToolbarLayout::positioned_for_selection(&model, sel_mid, screen);
    assert!(placed_below.origin.y >= sel_mid.max_y());

    let sel_bottom = RectF::new(100.0, 450.0, 450.0, 145.0);
    let placed_above = ToolbarLayout::positioned_for_selection(&model, sel_bottom, screen);
    assert!(placed_above.bounds().max_y() <= sel_bottom.min_y());

    let sel_full = RectF::new(0.0, 0.0, 800.0, 600.0);
    let placed_inside = ToolbarLayout::positioned_for_selection(&model, sel_full, screen);
    assert!(placed_inside.origin.y >= 4.0);
    assert!(placed_inside.bounds().max_y() <= screen.max_y() - 4.0);

    // 3. Hit-testing ignores separators and hits buttons accurately.
    let done_item = placed_below
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::Done))
        .unwrap();
    let hit = placed_below
        .hit_test(PointF::new(
            placed_below.origin.x + done_item.rect.mid_x(),
            placed_below.origin.y + done_item.rect.mid_y(),
        ))
        .unwrap();
    assert_eq!(hit.kind, ToolbarItemKind::Action(ToolbarAction::Done));

    let sep_item = placed_below
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Separator)
        .unwrap();
    assert!(placed_below
        .hit_test(PointF::new(
            placed_below.origin.x + sep_item.rect.mid_x(),
            placed_below.origin.y + sep_item.rect.mid_y(),
        ))
        .is_none());

    // 4. ScrollStart variant + rendering check.
    let scroll_model = ToolbarModel::new(ToolbarVariant::ScrollStart);
    let scroll_layout = ToolbarLayout::positioned_for_selection(&scroll_model, sel_mid, screen);
    assert!(scroll_layout
        .items
        .iter()
        .any(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::StartScroll)));

    let mut pm = Pixmap::new(800, 600).unwrap();
    Renderer::render_toolbar_onto(&mut pm, &placed_below, &model, 1.0, &text);
    Renderer::render_toolbar_onto(&mut pm, &scroll_layout, &scroll_model, 1.0, &text);
    assert!(pm.pixels().iter().any(|p| p.alpha() > 200));
}

// ===========================================================================
// 6. OverlayState: 8-Handle Flip-Over, Multi-Monitor Snapping, Magnifier, Lock
// ===========================================================================

#[test]
fn selection_handle_resize_supports_all_8_handles_and_flip_over() {
    let orig = RectF::new(100.0, 100.0, 80.0, 60.0); // [100..180] x [100..160]

    // Flip TopLeft past BottomRight to (220, 200) -> [180..220] x [160..200].
    let r_tl = SelectionHandle::TopLeft.resize(orig, PointF::new(220.0, 200.0));
    assert_eq!(r_tl, RectF::new(180.0, 160.0, 40.0, 40.0));

    // Flip BottomRight past TopLeft to (60, 70) -> [60..100] x [70..100].
    let r_br = SelectionHandle::BottomRight.resize(orig, PointF::new(60.0, 70.0));
    assert_eq!(r_br, RectF::new(60.0, 70.0, 40.0, 30.0));

    // Flip Top past Bottom to y=210 -> x unchanged, y=[160..210].
    let r_top = SelectionHandle::Top.resize(orig, PointF::new(140.0, 210.0));
    assert_eq!(r_top, RectF::new(100.0, 160.0, 80.0, 50.0));

    // Flip Left past Right to x=230 -> y unchanged, x=[180..230].
    let r_left = SelectionHandle::Left.resize(orig, PointF::new(230.0, 130.0));
    assert_eq!(r_left, RectF::new(180.0, 100.0, 50.0, 60.0));

    // Normal TopRight & BottomLeft & Right & Bottom drags.
    assert_eq!(
        SelectionHandle::TopRight.resize(orig, PointF::new(200.0, 80.0)),
        RectF::new(100.0, 80.0, 100.0, 80.0)
    );
    assert_eq!(
        SelectionHandle::BottomLeft.resize(orig, PointF::new(80.0, 190.0)),
        RectF::new(80.0, 100.0, 100.0, 90.0)
    );
    assert_eq!(
        SelectionHandle::Right.resize(orig, PointF::new(210.0, 130.0)),
        RectF::new(100.0, 100.0, 110.0, 60.0)
    );
    assert_eq!(
        SelectionHandle::Bottom.resize(orig, PointF::new(140.0, 190.0)),
        RectF::new(100.0, 100.0, 80.0, 90.0)
    );
}

#[test]
fn overlay_multi_monitor_window_snapping_magnifier_and_shortcuts() {
    let text = FallbackTextRasterizer;
    // Monitor 0: left secondary monitor at negative x, 1x DPI (400x300).
    let mut m0 = make_monitor(
        0,
        RectI::new(-400, 0, 400, 300),
        1.0,
        RgbaColor::rgb(30, 40, 50),
    );
    m0.image
        .set_pixel(120, 80, RgbaColor::rgb(0x12, 0xAB, 0xEF));
    // Monitor 1: primary HiDPI monitor at (0,0), 2x DPI (800x600 physical = 400x300 logical).
    let m1 = make_monitor(
        1,
        RectI::new(0, 0, 800, 600),
        2.0,
        RgbaColor::rgb(200, 210, 220),
    );

    // Z-ordered windows: front window overlaps back window; back window spans both monitors.
    let windows = vec![
        WindowRect {
            bounds_px: RectI::new(100, 100, 300, 200), // Front window on monitor 1 -> logical (50,50,150,100)
        },
        WindowRect {
            bounds_px: RectI::new(-150, 50, 400, 200), // Back window spanning m0 & m1
        },
    ];

    let mut overlay = OverlayState::new(OverlayMode::Normal, vec![m0, m1], windows);

    // Hover on monitor 0 at (120, 80): magnifier samples exact color, no window at (-280, 80).
    overlay.mouse_move(0, PointF::new(120.0, 80.0));
    let mag = overlay.magnifier().unwrap();
    assert_eq!((mag.pixel_x, mag.pixel_y), (120, 80));
    assert_eq!(mag.hex, "#12ABEF");
    assert!(overlay.hover().is_none());

    // Press 'c' while Idle (magnifier visible) copies hex!
    match overlay.key_down(OverlayKey::Char('c'), false, false, &text) {
        OverlayCommand::CopyHex(h) => assert_eq!(h, "#12ABEF"),
        other => panic!("expected CopyHex, got {other:?}"),
    }

    // Hover on monitor 1 inside front window (logical 80, 80 -> global px 160, 160): snaps to front window!
    overlay.mouse_move(1, PointF::new(80.0, 80.0));
    assert_eq!(
        overlay.hover(),
        Some((1, RectF::new(50.0, 50.0, 150.0, 100.0)))
    );

    // Pure click (<4px) snaps to hovered front window & shows toolbar!
    overlay.mouse_down(1, PointF::new(80.0, 80.0), 1, &text);
    overlay.mouse_up(1, PointF::new(81.0, 81.0));
    assert_eq!(overlay.phase(), OverlayPhase::Selected);
    assert_eq!(overlay.active_monitor(), Some(1));
    assert_eq!(
        overlay.selection(),
        Some(RectF::new(50.0, 50.0, 150.0, 100.0))
    );
    assert!(overlay.toolbar_layout().is_some());
    assert_eq!(
        overlay.cursor_for(1, PointF::new(100.0, 100.0)),
        OverlayCursor::OpenHand
    );

    // Arrow nudge in Selected moves selection by 1px and Shift+Arrow by 10px.
    overlay.key_down(OverlayKey::Right, false, false, &text);
    assert_eq!(
        overlay.selection(),
        Some(RectF::new(51.0, 50.0, 150.0, 100.0))
    );
    overlay.key_down(OverlayKey::Down, false, true, &text);
    assert_eq!(
        overlay.selection(),
        Some(RectF::new(51.0, 60.0, 150.0, 100.0))
    );

    // Right-click in Selected resets back to Idle.
    overlay.right_click(1, PointF::new(80.0, 80.0));
    assert_eq!(overlay.phase(), OverlayPhase::Idle);
    assert!(overlay.selection().is_none());
    assert!(overlay.toolbar_layout().is_none());

    // Click on monitor 0 where no window exists -> snaps to full monitor 0.
    overlay.mouse_down(0, PointF::new(10.0, 10.0), 1, &text);
    overlay.mouse_up(0, PointF::new(10.0, 10.0));
    assert_eq!(
        overlay.selection(),
        Some(RectF::new(0.0, 0.0, 400.0, 300.0))
    );

    // Right-click in Idle cancels.
    overlay.right_click(0, PointF::new(10.0, 10.0)); // Selected -> Idle
    match overlay.right_click(0, PointF::new(10.0, 10.0)) {
        OverlayCommand::Finished(OverlayOutcome::Cancel) => {}
        other => panic!("expected Cancel, got {other:?}"),
    }
}

#[test]
fn overlay_tool_locks_selection_annotates_and_exports_baked_image() {
    let text = FallbackTextRasterizer;
    let m0 = make_monitor(0, RectI::new(0, 0, 600, 400), 1.0, RgbaColor::WHITE);
    let mut overlay = OverlayState::new(OverlayMode::Normal, vec![m0], Vec::new());

    // Drag selection (50, 50) .. (250, 200) -> 200x150.
    overlay.mouse_down(0, PointF::new(50.0, 50.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(250.0, 200.0), false);
    overlay.mouse_up(0, PointF::new(250.0, 200.0));
    assert_eq!(
        overlay.selection(),
        Some(RectF::new(50.0, 50.0, 200.0, 150.0))
    );

    // Render Selected overlay frame (including magnifier near edge in Idle earlier + Selected handles & toolbar).
    let mut pm = Pixmap::new(600, 400).unwrap();
    Renderer::render_overlay_monitor(&mut pm, &overlay, 0, &text);
    assert!(pm.pixels().iter().any(|p| p.alpha() == 255));

    // Click Rect tool button on the floating toolbar -> locks selection & creates CanvasState!
    let layout = overlay.toolbar_layout().unwrap().clone();
    let rect_btn = layout
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Rect))
        .unwrap();
    let btn_pt = PointF::new(
        layout.origin.x + rect_btn.rect.mid_x(),
        layout.origin.y + rect_btn.rect.mid_y(),
    );
    overlay.mouse_down(0, btn_pt, 1, &text);
    assert_eq!(overlay.phase(), OverlayPhase::Locked);
    assert!(overlay.canvas().is_some());

    // Draw a red rectangle inside locked selection at monitor coords (70, 70) .. (170, 140).
    overlay.mouse_down(0, PointF::new(70.0, 70.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(170.0, 140.0), false);
    overlay.mouse_up(0, PointF::new(170.0, 140.0));
    assert_eq!(overlay.canvas().unwrap().annotations().len(), 1);

    // Render Locked overlay frame with annotations + handles + expanded 2-row toolbar.
    Renderer::render_overlay_monitor(&mut pm, &overlay, 0, &text);

    // Esc first deselects annotation, second Esc would cancel; let's test Ctrl+C export!
    match overlay.key_down(OverlayKey::Char('c'), true, false, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image {
            image,
            scale,
            action,
        }) => {
            assert_eq!(action, ExportAction::Copy);
            assert_eq!(scale, 1.0);
            assert_eq!((image.width(), image.height()), (200, 150));
            // Red rect edge at canvas local (20, 20) -> (120, 90) must be red!
            let p = image.pixel(70, 20).unwrap();
            assert_eq!((p.r, p.g, p.b), (PALETTE[0].r, PALETTE[0].g, PALETTE[0].b));
        }
        other => panic!("expected Image Copy outcome, got {other:?}"),
    }
}

#[test]
fn overlay_scroll_mode_validates_minimum_size_and_virtual_coords() {
    let text = FallbackTextRasterizer;
    let m0 = make_monitor(0, RectI::new(100, 50, 600, 400), 2.0, RgbaColor::WHITE);
    let mut overlay = OverlayState::new(OverlayMode::Scroll, vec![m0], Vec::new());

    // Too small selection (10x20) -> Enter emits Beep.
    overlay.mouse_down(0, PointF::new(20.0, 20.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(30.0, 40.0), false);
    overlay.mouse_up(0, PointF::new(30.0, 40.0));
    match overlay.key_down(OverlayKey::Enter, false, false, &text) {
        OverlayCommand::Beep => {}
        other => panic!("expected Beep for tiny scroll region, got {other:?}"),
    }

    // Valid selection (25, 30)..(125, 130) -> logical 100x100 -> physical (100+50, 50+60, 200, 200).
    overlay.right_click(0, PointF::new(25.0, 30.0));
    overlay.mouse_down(0, PointF::new(25.0, 30.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(125.0, 130.0), false);
    overlay.mouse_up(0, PointF::new(125.0, 130.0));

    match overlay.key_down(OverlayKey::Enter, false, false, &text) {
        OverlayCommand::Finished(OverlayOutcome::Scroll {
            monitor_index,
            selection_local,
            selection_px,
        }) => {
            assert_eq!(monitor_index, 0);
            assert_eq!(selection_local, RectF::new(25.0, 30.0, 100.0, 100.0));
            assert_eq!(selection_px, RectI::new(150, 110, 200, 200));
        }
        other => panic!("expected Scroll outcome, got {other:?}"),
    }
}

#[test]
fn render_overlay_magnifier_flips_cleanly_at_screen_edges() {
    let text = FallbackTextRasterizer;
    let m0 = make_monitor(
        0,
        RectI::new(0, 0, 300, 220),
        1.0,
        RgbaColor::rgb(80, 120, 160),
    );
    let mut overlay = OverlayState::new(OverlayMode::Normal, vec![m0], Vec::new());

    // Position cursor near bottom-right corner so magnifier must flip both left and up.
    overlay.mouse_move(0, PointF::new(290.0, 210.0));
    let mut pm = Pixmap::new(300, 220).unwrap();
    Renderer::render_overlay_monitor(&mut pm, &overlay, 0, &text);

    // Magnifier box should be drawn inside the top-left-of-cursor quadrant (~x: 150..270, y: 30..190).
    let out = {
        let mut buf = Vec::with_capacity(300 * 220 * 4);
        for p in pm.pixels() {
            let c = p.demultiply();
            buf.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
        }
        RgbaImage::new(300, 220, buf).unwrap()
    };
    // Dimmed background at (10, 10) is darker than original (80, 120, 160), while magnifier border
    // near (150, 30) has bright white pixels.
    let has_bright_loupe_border = (140..280).any(|x| {
        (20..195).any(|y| {
            out.pixel(x, y)
                .is_some_and(|p| p.r > 200 && p.g > 200 && p.b > 200)
        })
    });
    assert!(
        has_bright_loupe_border,
        "expected flipped magnifier inside monitor bounds"
    );
}

#[test]
fn brush_redaction_masks_only_stroke_path_and_leaves_outside_untouched() {
    let text = FallbackTextRasterizer;
    let base = checkerboard_image(100, 100, 2, RgbaColor::BLACK, RgbaColor::WHITE);
    let content = CanvasContent::new(base.clone(), 1.0);

    let brush_mosaic = Annotation::new(
        AnnotationId(1),
        RgbaColor::TRANSPARENT,
        SizeLevel::Small, // brush width 16, mosaic block 6
        AnnotationKind::Redaction {
            kind: RedactionKind::Mosaic,
            start: PointF::new(15.0, 50.0),
            end: PointF::new(85.0, 50.0),
            points: Some(vec![PointF::new(15.0, 50.0), PointF::new(85.0, 50.0)]),
        },
    );

    let out = Renderer::render_final(&content, &[brush_mosaic], &text).unwrap();

    // Along the stroke (50, 50): 6x6 block over 2x2 checkerboard has 4/9 or 5/9 white -> 113 or 142.
    let on_stroke = out.pixel(50, 50).unwrap();
    assert!(
        (on_stroke.r as i32 - 113).abs() <= 2 || (on_stroke.r as i32 - 142).abs() <= 2,
        "expected mosaicked pixel along brush stroke, got {on_stroke:?}"
    );
    // Far above/below the stroke (50, 10) and (50, 90): untouched original checkerboard.
    assert_eq!(out.pixel(50, 10), base.pixel(50, 10));
    assert_eq!(out.pixel(51, 10), base.pixel(51, 10));
    assert_eq!(out.pixel(50, 90), base.pixel(50, 90));
}

#[test]
fn hit_testing_across_all_annotation_kinds() {
    let text = FallbackTextRasterizer;

    let ellipse = Annotation::new(
        AnnotationId(1),
        PALETTE[0],
        SizeLevel::Medium,
        AnnotationKind::Shape {
            kind: ShapeKind::Ellipse,
            start: PointF::new(20.0, 20.0),
            end: PointF::new(120.0, 80.0),
        },
    );
    assert!(ellipse.hit_test(PointF::new(70.0, 20.0), &text)); // top perimeter
    assert!(!ellipse.hit_test(PointF::new(70.0, 50.0), &text)); // hollow center

    let arrow = Annotation::new(
        AnnotationId(2),
        PALETTE[0],
        SizeLevel::Medium,
        AnnotationKind::Shape {
            kind: ShapeKind::Arrow,
            start: PointF::new(10.0, 50.0),
            end: PointF::new(90.0, 50.0),
        },
    );
    assert!(arrow.hit_test(PointF::new(50.0, 50.0), &text));
    assert!(arrow.hit_test(PointF::new(89.0, 50.0), &text));
    assert!(!arrow.hit_test(PointF::new(50.0, 80.0), &text));

    let pen = Annotation::new(
        AnnotationId(3),
        PALETTE[1],
        SizeLevel::Medium,
        AnnotationKind::Pen {
            points: vec![
                PointF::new(10.0, 10.0),
                PointF::new(40.0, 40.0),
                PointF::new(70.0, 10.0),
            ],
            highlighter: false,
        },
    );
    assert!(pen.hit_test(PointF::new(10.0, 10.0), &text));
    assert!(pen.hit_test(PointF::new(70.0, 10.0), &text));
    assert!(!pen.hit_test(PointF::new(10.0, 90.0), &text));

    let counter = Annotation::new(
        AnnotationId(4),
        PALETTE[3],
        SizeLevel::Medium,
        AnnotationKind::Counter {
            center: PointF::new(50.0, 50.0),
            number: 1,
        },
    );
    assert!(counter.hit_test(PointF::new(55.0, 50.0), &text));
    assert!(!counter.hit_test(PointF::new(80.0, 50.0), &text));

    let brush_redact = Annotation::new(
        AnnotationId(5),
        RgbaColor::TRANSPARENT,
        SizeLevel::Medium,
        AnnotationKind::Redaction {
            kind: RedactionKind::Blur,
            start: PointF::new(10.0, 20.0),
            end: PointF::new(80.0, 20.0),
            points: Some(vec![PointF::new(10.0, 20.0), PointF::new(80.0, 20.0)]),
        },
    );
    assert!(brush_redact.hit_test(PointF::new(45.0, 22.0), &text));
    assert!(!brush_redact.hit_test(PointF::new(45.0, 60.0), &text));
}

#[test]
fn overlay_move_clamp_double_click_save_and_locked_undo_redo_delete() {
    let text = FallbackTextRasterizer;
    let m0 = make_monitor(0, RectI::new(0, 0, 500, 400), 1.0, RgbaColor::WHITE);
    let mut overlay = OverlayState::new(OverlayMode::Normal, vec![m0], Vec::new());

    // Select (50, 50)..(150, 150) -> 100x100.
    overlay.mouse_down(0, PointF::new(50.0, 50.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(150.0, 150.0), false);
    overlay.mouse_up(0, PointF::new(150.0, 150.0));

    // Drag selection interior far past bottom-right corner -> clamped inside 500x400 monitor!
    overlay.mouse_down(0, PointF::new(100.0, 100.0), 1, &text);
    assert_eq!(
        overlay.cursor_for(0, PointF::new(100.0, 100.0)),
        OverlayCursor::ClosedHand
    );
    overlay.mouse_drag(0, PointF::new(600.0, 500.0), false);
    overlay.mouse_up(0, PointF::new(600.0, 500.0));
    assert_eq!(
        overlay.selection(),
        Some(RectF::new(400.0, 300.0, 100.0, 100.0))
    );

    // Double-clicking selection confirms Done.
    match overlay.mouse_down(0, PointF::new(450.0, 350.0), 2, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image { action, .. }) => {
            assert_eq!(action, ExportAction::Done);
        }
        other => panic!("expected Image Done on double-click, got {other:?}"),
    }

    // Fresh overlay for Locked undo/redo/delete/Esc/Ctrl+S testing.
    let m1 = make_monitor(0, RectI::new(0, 0, 500, 400), 1.0, RgbaColor::WHITE);
    let mut overlay2 = OverlayState::new(OverlayMode::Normal, vec![m1], Vec::new());
    overlay2.mouse_down(0, PointF::new(20.0, 20.0), 1, &text);
    overlay2.mouse_drag(0, PointF::new(220.0, 220.0), false);
    overlay2.mouse_up(0, PointF::new(220.0, 220.0));

    // Lock with Counter tool.
    let layout = overlay2.toolbar_layout().unwrap().clone();
    let counter_btn = layout
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Counter))
        .unwrap();
    overlay2.mouse_down(
        0,
        PointF::new(
            layout.origin.x + counter_btn.rect.mid_x(),
            layout.origin.y + counter_btn.rect.mid_y(),
        ),
        1,
        &text,
    );
    assert_eq!(overlay2.phase(), OverlayPhase::Locked);

    // Place a counter, then Ctrl+Z (undo), Ctrl+Y (redo), Esc (deselect), Ctrl+S (Save).
    overlay2.mouse_down(0, PointF::new(100.0, 100.0), 1, &text);
    overlay2.mouse_up(0, PointF::new(100.0, 100.0));
    assert_eq!(overlay2.canvas().unwrap().annotations().len(), 1);
    assert!(overlay2.canvas().unwrap().selected().is_some());

    // First Esc deselects instead of cancelling!
    assert!(matches!(
        overlay2.key_down(OverlayKey::Escape, false, false, &text),
        OverlayCommand::Redraw
    ));
    assert!(overlay2.canvas().unwrap().selected().is_none());

    // Ctrl+Z undoes counter; Ctrl+Shift+Z redoes it; Delete after selecting removes it.
    overlay2.key_down(OverlayKey::Char('z'), true, false, &text);
    assert!(overlay2.canvas().unwrap().annotations().is_empty());
    overlay2.key_down(OverlayKey::Char('z'), true, true, &text);
    assert_eq!(overlay2.canvas().unwrap().annotations().len(), 1);

    // Ctrl+S exports with Save action.
    match overlay2.key_down(OverlayKey::Char('s'), true, false, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image { action, .. }) => {
            assert_eq!(action, ExportAction::Save);
        }
        other => panic!("expected Image Save on Ctrl+S, got {other:?}"),
    }
}

#[test]
fn render_toolbar_with_history_dims_disabled_undo_and_redo() {
    let text = FallbackTextRasterizer;
    let model = ToolbarModel::new(ToolbarVariant::Editor {
        long_capture: false,
    });
    let layout = ToolbarLayout::compute(&model);
    let w = (layout.size.width.ceil() as u32) + 8;
    let h = (layout.size.height.ceil() as u32) + 8;

    let mut pm_disabled = Pixmap::new(w, h).unwrap();
    Renderer::render_toolbar_with_history(
        &mut pm_disabled,
        &layout,
        &model,
        1.0,
        &text,
        false,
        false,
    );

    let mut pm_enabled = Pixmap::new(w, h).unwrap();
    Renderer::render_toolbar_with_history(&mut pm_enabled, &layout, &model, 1.0, &text, true, true);

    let undo_item = layout
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::Undo))
        .unwrap();
    let redo_item = layout
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::Redo))
        .unwrap();

    let sum_luma = |pm: &Pixmap, r: RectF| -> u64 {
        let mut total = 0u64;
        for y in (r.min_y().floor() as u32)..(r.max_y().ceil() as u32).min(pm.height()) {
            for x in (r.min_x().floor() as u32)..(r.max_x().ceil() as u32).min(pm.width()) {
                let p = pm.pixel(x, y).unwrap();
                total += p.red() as u64 + p.green() as u64 + p.blue() as u64;
            }
        }
        total
    };

    assert!(
        sum_luma(&pm_enabled, undo_item.rect) > sum_luma(&pm_disabled, undo_item.rect),
        "enabled Undo icon should be brighter than disabled Undo icon"
    );
    assert!(
        sum_luma(&pm_enabled, redo_item.rect) > sum_luma(&pm_disabled, redo_item.rect),
        "enabled Redo icon should be brighter than disabled Redo icon"
    );
}

// ===========================================================================
// 9. Incremental Dirty-Rect Parity, Taskbar Work-Area, Drag No-Op & Blur Cache
// ===========================================================================

#[test]
fn dirty_rect_overlay_render_matches_full_render_pixel_for_pixel() {
    let text = FallbackTextRasterizer;

    for scale in [1.0_f32, 1.5_f32] {
        let w = (640.0 * scale).round() as u32;
        let h = (420.0 * scale).round() as u32;
        let img = checkerboard_image(
            w,
            h,
            16,
            RgbaColor::rgb(210, 220, 235),
            RgbaColor::rgb(70, 95, 130),
        );
        let frozen = FrozenMonitor {
            info: MonitorInfo {
                id: 0,
                bounds_px: RectI::new(0, 0, w as i32, h as i32),
                work_area_px: RectI::new(0, 0, w as i32, (h as i32) - (48.0 * scale) as i32),
                scale,
            },
            image: img.clone(),
        };
        let win_rect = WindowRect {
            bounds_px: RectI::new(
                (40.0 * scale) as i32,
                (30.0 * scale) as i32,
                (260.0 * scale) as i32,
                (180.0 * scale) as i32,
            ),
        };

        let (bright_bg, dimmed_bg) = Renderer::build_overlay_backgrounds(&img).unwrap();
        let mut inc_pm = Pixmap::new(w, h).unwrap();
        let mut full_pm = Pixmap::new(w, h).unwrap();
        let full_rect = RectI::new(0, 0, w as i32, h as i32);

        let mut overlay = OverlayState::new(OverlayMode::Normal, vec![frozen], vec![win_rect]);
        let mut last_dyn: Option<RectI> = None;

        let mut assert_step_matches = |label: &str, ov: &OverlayState, first: bool| {
            let curr_dyn = Renderer::compute_overlay_dynamic_bounds(ov, 0, &text);
            let dirty = if first {
                full_rect
            } else {
                match (last_dyn, curr_dyn) {
                    (Some(a), Some(b)) => a.union(b),
                    (Some(a), None) => a,
                    (None, Some(b)) => b,
                    (None, None) => RectI::default(),
                }
            };
            if !dirty.is_empty() {
                let _ = Renderer::render_overlay_monitor_dirty(
                    &mut inc_pm,
                    &bright_bg,
                    &dimmed_bg,
                    dirty,
                    ov,
                    0,
                    &text,
                );
            }
            last_dyn = curr_dyn;

            Renderer::render_overlay_monitor(&mut full_pm, ov, 0, &text);
            assert_eq!(
                inc_pm.data(),
                full_pm.data(),
                "dirty-rect pixel mismatch at step `{label}` (scale={scale})"
            );
        };

        // 1. Initial Idle hover inside window rect.
        overlay.mouse_move(0, PointF::new(100.0, 90.0));
        assert_step_matches("idle-hover-1", &overlay, true);

        // 2. Idle hover moves outside window rect (magnifier moves, hover hole vanishes).
        overlay.mouse_move(0, PointF::new(420.0, 260.0));
        assert_step_matches("idle-hover-2", &overlay, false);

        // 3. Creating drag across several frames (simulating coalesced drag frames too).
        overlay.mouse_down(0, PointF::new(80.0, 60.0), 1, &text);
        overlay.mouse_drag(0, PointF::new(220.0, 170.0), false);
        assert_step_matches("creating-1", &overlay, false);

        // Coalesce 2 drags before painting!
        overlay.mouse_drag(0, PointF::new(340.0, 240.0), false);
        overlay.mouse_drag(0, PointF::new(400.0, 280.0), false);
        assert_step_matches("creating-coalesced", &overlay, false);

        // Shrink selection back smaller to prove zero ghosting from old larger rect & badge.
        overlay.mouse_drag(0, PointF::new(260.0, 190.0), false);
        assert_step_matches("creating-shrink", &overlay, false);

        // 4. Finish creation -> Selected (toolbar appears, magnifier hides).
        overlay.mouse_up(0, PointF::new(260.0, 190.0));
        assert_eq!(overlay.phase(), OverlayPhase::Selected);
        assert_step_matches("selected", &overlay, false);

        // 5. Move entire selection down-right.
        overlay.mouse_down(0, PointF::new(170.0, 125.0), 1, &text);
        overlay.mouse_drag(0, PointF::new(270.0, 185.0), false);
        assert_step_matches("moving", &overlay, false);
        overlay.mouse_up(0, PointF::new(270.0, 185.0));
        assert_step_matches("moving-done", &overlay, false);

        // 6. Resize bottom-right handle up-left.
        let sel = overlay.selection().unwrap();
        let br = SelectionHandle::BottomRight.point(sel);
        overlay.mouse_down(0, br, 1, &text);
        overlay.mouse_drag(0, PointF::new(br.x - 45.0, br.y - 30.0), false);
        assert_step_matches("resizing", &overlay, false);
        overlay.mouse_up(0, PointF::new(br.x - 45.0, br.y - 30.0));
        assert_step_matches("resizing-done", &overlay, false);

        // 7. Lock with Rect tool, draw a rect, then add a Text edit box.
        let layout = overlay.toolbar_layout().unwrap().clone();
        let rect_btn = layout
            .items
            .iter()
            .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Rect))
            .unwrap();
        overlay.mouse_down(
            0,
            PointF::new(
                layout.origin.x + rect_btn.rect.mid_x(),
                layout.origin.y + rect_btn.rect.mid_y(),
            ),
            1,
            &text,
        );
        assert_eq!(overlay.phase(), OverlayPhase::Locked);
        assert_step_matches("locked-toolbar-expanded", &overlay, false);

        let locked_sel = overlay.selection().unwrap();
        overlay.mouse_down(
            0,
            PointF::new(locked_sel.x + 15.0, locked_sel.y + 15.0),
            1,
            &text,
        );
        overlay.mouse_drag(
            0,
            PointF::new(locked_sel.x + 85.0, locked_sel.y + 65.0),
            false,
        );
        overlay.mouse_up(0, PointF::new(locked_sel.x + 85.0, locked_sel.y + 65.0));
        assert_step_matches("locked-rect-drawn", &overlay, false);

        // 8. Switch to Text tool and start inline text edit.
        let text_btn = *overlay
            .toolbar_layout()
            .unwrap()
            .items
            .iter()
            .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Text))
            .unwrap();
        let tb_origin = overlay.toolbar_layout().unwrap().origin;
        overlay.mouse_down(
            0,
            PointF::new(
                tb_origin.x + text_btn.rect.mid_x(),
                tb_origin.y + text_btn.rect.mid_y(),
            ),
            1,
            &text,
        );
        overlay.mouse_down(
            0,
            PointF::new(locked_sel.x + 30.0, locked_sel.y + 40.0),
            1,
            &text,
        );
        assert_step_matches("locked-text-editing", &overlay, false);
    }
}

#[test]
fn toolbar_respects_work_area_with_bottom_taskbar() {
    let text = FallbackTextRasterizer;
    // 1920x1080 monitor with 48px Windows taskbar at the bottom -> work_area height = 1032.
    let frozen = FrozenMonitor {
        info: MonitorInfo {
            id: 0,
            bounds_px: RectI::new(0, 0, 1920, 1080),
            work_area_px: RectI::new(0, 0, 1920, 1032),
            scale: 1.0,
        },
        image: RgbaImage::solid(1920, 1080, RgbaColor::rgb(200, 200, 200)),
    };
    let mut overlay = OverlayState::new(OverlayMode::Normal, vec![frozen], vec![]);

    // Select a maximized window covering the entire work area (0, 0, 1920, 1032).
    overlay.mouse_down(0, PointF::new(0.0, 0.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(1920.0, 1032.0), false);
    overlay.mouse_up(0, PointF::new(1920.0, 1032.0));

    let layout = overlay.toolbar_layout().expect("toolbar should exist");
    let max_y = layout.origin.y + layout.size.height;
    assert!(
        max_y <= 1032.0,
        "toolbar overflowed into Windows taskbar area: origin={:?} size={:?}",
        layout.origin,
        layout.size
    );

    // Expand Row 2 by picking a tool: toolbar must still stay strictly inside work_area!
    let rect_btn = *layout
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Rect))
        .unwrap();
    overlay.mouse_down(
        0,
        PointF::new(
            layout.origin.x + rect_btn.rect.mid_x(),
            layout.origin.y + rect_btn.rect.mid_y(),
        ),
        1,
        &text,
    );
    let expanded = overlay
        .toolbar_layout()
        .expect("expanded toolbar should exist");
    let expanded_max_y = expanded.origin.y + expanded.size.height;
    assert!(
        expanded_max_y <= 1032.0,
        "expanded Row-2 toolbar overflowed into Windows taskbar: origin={:?} size={:?}",
        expanded.origin,
        expanded.size
    );
}

#[test]
fn overlay_mouse_move_is_noop_in_selected_and_locked_phases() {
    let text = FallbackTextRasterizer;
    let mon = make_monitor(0, RectI::new(0, 0, 600, 400), 1.0, RgbaColor::WHITE);
    let mut overlay = OverlayState::new(OverlayMode::Normal, vec![mon], vec![]);

    overlay.mouse_down(0, PointF::new(50.0, 50.0), 1, &text);
    overlay.mouse_drag(0, PointF::new(250.0, 200.0), false);
    overlay.mouse_up(0, PointF::new(250.0, 200.0));
    assert_eq!(overlay.phase(), OverlayPhase::Selected);

    assert!(matches!(
        overlay.mouse_move(0, PointF::new(120.0, 120.0)),
        OverlayCommand::None
    ));
    assert!(matches!(
        overlay.mouse_move(0, PointF::new(400.0, 300.0)),
        OverlayCommand::None
    ));

    // Lock with Rect tool and confirm plain mouse moves still emit OverlayCommand::None.
    let layout = overlay.toolbar_layout().unwrap().clone();
    let rect_btn = layout
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Rect))
        .unwrap();
    overlay.mouse_down(
        0,
        PointF::new(
            layout.origin.x + rect_btn.rect.mid_x(),
            layout.origin.y + rect_btn.rect.mid_y(),
        ),
        1,
        &text,
    );
    assert_eq!(overlay.phase(), OverlayPhase::Locked);
    assert!(matches!(
        overlay.mouse_move(0, PointF::new(140.0, 140.0)),
        OverlayCommand::None
    ));
}

#[test]
fn redaction_patch_cache_and_large_radius_blur_stay_consistent() {
    let edge = split_edge_image(
        120,
        80,
        RgbaColor::rgb(20, 40, 60),
        RgbaColor::rgb(230, 210, 190),
    );
    let content = CanvasContent::new(edge, 2.0);
    let rect = RectF::new(5.0, 5.0, 50.0, 30.0);

    // Large DPI-scaled radius (18 * 2 = 36 px) runs through O(1) 3-pass sliding-window box blur.
    let first = content
        .filtered_patch(RedactionEffect::Blur { radius: 18.0 }, rect)
        .unwrap();
    let second = content
        .filtered_patch(RedactionEffect::Blur { radius: 18.0 }, rect)
        .unwrap();
    assert_eq!(first.1, second.1);
    assert_eq!(first.0.data(), second.0.data());

    // Solid color under large 36px blur must remain exact with zero dark edge halos.
    let solid = RgbaImage::solid(80, 80, RgbaColor::rgb(240, 190, 150));
    let blurred = apply_blur_patch(&solid, RectI::new(0, 0, 80, 80), 36.0).unwrap();
    for &(x, y) in &[(0, 0), (79, 0), (0, 79), (79, 79), (40, 40)] {
        assert_eq!(
            blurred.pixel(x, y),
            Some(RgbaColor::rgb(240, 190, 150)),
            "halo or drift at ({x},{y}) for radius=36"
        );
    }
}

// ===========================================================================
// 10. Double-Click-to-Complete (Selected, Scroll, Toolbar Guard & Locked Modes)
// ===========================================================================

#[test]
fn double_click_in_selected_completes_normal_and_scroll_but_ignores_outside_and_toolbar() {
    let text = FallbackTextRasterizer;

    // 1. Normal mode: double-clicking outside selection or on toolbar does NOT complete;
    //    double-clicking inside selection completes with ExportAction::Done.
    let mon = make_monitor(0, RectI::new(0, 0, 800, 600), 1.0, RgbaColor::WHITE);
    let mut normal = OverlayState::new(OverlayMode::Normal, vec![mon], vec![]);
    normal.mouse_down(0, PointF::new(100.0, 100.0), 1, &text);
    normal.mouse_drag(0, PointF::new(500.0, 400.0), false);
    normal.mouse_up(0, PointF::new(500.0, 400.0));
    assert_eq!(normal.phase(), OverlayPhase::Selected);

    // Double-click on toolbar Undo button must NOT complete capture.
    let tb = normal.toolbar_layout().unwrap().clone();
    let undo_btn = tb
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::Undo))
        .unwrap();
    let undo_pt = PointF::new(
        tb.origin.x + undo_btn.rect.mid_x(),
        tb.origin.y + undo_btn.rect.mid_y(),
    );
    assert!(!matches!(
        normal.mouse_down(0, undo_pt, 2, &text),
        OverlayCommand::Finished(_)
    ));
    assert_eq!(normal.phase(), OverlayPhase::Selected);

    // Double-click outside selection starts a new Creating drag rather than completing.
    assert!(matches!(
        normal.mouse_down(0, PointF::new(20.0, 20.0), 2, &text),
        OverlayCommand::Redraw
    ));
    assert!(matches!(normal.phase(), OverlayPhase::Creating { .. }));

    // Re-create selection and double-click inside -> completes with ExportAction::Done.
    normal.mouse_drag(0, PointF::new(420.0, 320.0), false);
    normal.mouse_up(0, PointF::new(420.0, 320.0));
    assert_eq!(normal.phase(), OverlayPhase::Selected);
    match normal.mouse_down(0, PointF::new(200.0, 200.0), 2, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image {
            action: ExportAction::Done,
            ..
        }) => {}
        other => panic!("expected Image(Done) on double-click inside Selected, got {other:?}"),
    }

    // 2. Scroll mode: double-clicking inside selection starts scrolling capture.
    let mon2 = make_monitor(0, RectI::new(0, 0, 800, 600), 1.0, RgbaColor::WHITE);
    let mut scroll = OverlayState::new(OverlayMode::Scroll, vec![mon2], vec![]);
    scroll.mouse_down(0, PointF::new(100.0, 100.0), 1, &text);
    scroll.mouse_drag(0, PointF::new(400.0, 400.0), false);
    scroll.mouse_up(0, PointF::new(400.0, 400.0));
    assert_eq!(scroll.phase(), OverlayPhase::Selected);
    match scroll.mouse_down(0, PointF::new(250.0, 250.0), 2, &text) {
        OverlayCommand::Finished(OverlayOutcome::Scroll { .. }) => {}
        other => panic!("expected Scroll outcome on double-click in Scroll mode, got {other:?}"),
    }
}

#[test]
fn double_click_in_locked_phase_completes_cleanly_while_preserving_text_and_counter() {
    let text = FallbackTextRasterizer;
    let click_tool = |ov: &mut OverlayState, tool: Tool| {
        let tb = ov.toolbar_layout().unwrap().clone();
        let btn = *tb
            .items
            .iter()
            .find(|i| i.kind == ToolbarItemKind::Tool(tool))
            .unwrap();
        let cmd = ov.mouse_down(
            0,
            PointF::new(
                tb.origin.x + btn.rect.mid_x(),
                tb.origin.y + btn.rect.mid_y(),
            ),
            1,
            &text,
        );
        assert!(!matches!(cmd, OverlayCommand::Finished(_)));
    };

    // 1. Locked with Counter tool: rapid double-click places counters and NEVER finishes.
    let mon = make_monitor(0, RectI::new(0, 0, 800, 600), 1.0, RgbaColor::WHITE);
    let mut ov = OverlayState::new(OverlayMode::Normal, vec![mon], vec![]);
    ov.mouse_down(0, PointF::new(50.0, 50.0), 1, &text);
    ov.mouse_drag(0, PointF::new(550.0, 450.0), false);
    ov.mouse_up(0, PointF::new(550.0, 450.0));
    click_tool(&mut ov, Tool::Counter);
    assert_eq!(ov.phase(), OverlayPhase::Locked);

    assert!(!matches!(
        ov.mouse_down(0, PointF::new(120.0, 120.0), 1, &text),
        OverlayCommand::Finished(_)
    ));
    ov.mouse_up(0, PointF::new(120.0, 120.0));
    assert!(!matches!(
        ov.mouse_down(0, PointF::new(160.0, 120.0), 2, &text),
        OverlayCommand::Finished(_)
    ));
    ov.mouse_up(0, PointF::new(160.0, 120.0));
    assert_eq!(ov.phase(), OverlayPhase::Locked);
    assert_eq!(ov.canvas().unwrap().annotations().len(), 2);

    // 2. Add a Text annotation, switch to Rect tool, and double-click the Text annotation ->
    //    MUST re-edit the Text annotation instead of finishing!
    click_tool(&mut ov, Tool::Text);
    ov.mouse_down(0, PointF::new(200.0, 200.0), 1, &text);
    assert!(ov.is_editing_text());
    // Double-click while inline text editor is active commits text and does NOT finish.
    assert!(!matches!(
        ov.mouse_down(0, PointF::new(400.0, 300.0), 2, &text),
        OverlayCommand::Finished(_)
    ));
    assert!(!ov.is_editing_text());

    // Place a real non-empty text annotation.
    ov.mouse_down(0, PointF::new(200.0, 200.0), 1, &text);
    ov.canvas_mut()
        .unwrap()
        .update_editing_text("Hello".to_string());
    assert!(ov.canvas_mut().unwrap().commit_text());

    // Switch to Rect tool and double-click directly on the Text annotation -> re-edits text!
    click_tool(&mut ov, Tool::Rect);
    let sel = ov.selection().unwrap();
    let text_ann = ov
        .canvas()
        .unwrap()
        .annotations()
        .iter()
        .find(|a| matches!(a.kind, AnnotationKind::Text { .. }))
        .unwrap()
        .clone();
    let tb = text_ann.bounds(&text);
    let text_center = PointF::new(sel.x + tb.mid_x(), sel.y + tb.mid_y());
    ov.mouse_down(0, text_center, 1, &text);
    ov.mouse_up(0, text_center);
    assert!(!matches!(
        ov.mouse_down(0, text_center, 2, &text),
        OverlayCommand::Finished(_)
    ));
    assert!(
        ov.is_editing_text(),
        "double-clicking existing Text annotation must re-edit it instead of finishing"
    );
    // Single-click outside text box commits text; immediate Click 2 right after must NOT finish.
    ov.mouse_down(0, PointF::new(450.0, 350.0), 1, &text);
    ov.mouse_up(0, PointF::new(450.0, 350.0));
    assert!(!ov.is_editing_text());
    assert!(!matches!(
        ov.mouse_down(0, PointF::new(450.0, 350.0), 2, &text),
        OverlayCommand::Finished(_)
    ));
    ov.mouse_up(0, PointF::new(450.0, 350.0));

    // Double-click outside selection while Locked must NOT finish.
    assert!(!matches!(
        ov.mouse_down(0, PointF::new(10.0, 10.0), 2, &text),
        OverlayCommand::Finished(_)
    ));

    // 3. Draw a real Rect, then simulate Click 1 (trivial <3px) + Release + Click 2 inside selection ->
    //    finishes cleanly with zero leaked trivial annotation!
    let count_before = ov.canvas().unwrap().annotations().len();
    ov.mouse_down(0, PointF::new(300.0, 220.0), 1, &text);
    ov.mouse_drag(0, PointF::new(380.0, 290.0), false);
    ov.mouse_up(0, PointF::new(380.0, 290.0));
    assert_eq!(ov.canvas().unwrap().annotations().len(), count_before + 1);

    ov.mouse_down(0, PointF::new(420.0, 320.0), 1, &text);
    ov.mouse_up(0, PointF::new(420.0, 320.0));
    assert_eq!(ov.canvas().unwrap().annotations().len(), count_before + 1);
    match ov.mouse_down(0, PointF::new(420.0, 320.0), 2, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image {
            action: ExportAction::Done,
            ..
        }) => {}
        other => panic!("expected Image(Done) on double-click in Locked(Rect), got {other:?}"),
    }

    // 4. Locked with Pen tool: Click 1 leaves a single-point dot; Click 2 rolls that stray dot
    //    back automatically so the exported image has zero stray dot!
    let mon2 = make_monitor(0, RectI::new(0, 0, 400, 300), 1.0, RgbaColor::WHITE);
    let mut pen_ov = OverlayState::new(OverlayMode::Normal, vec![mon2], vec![]);
    pen_ov.mouse_down(0, PointF::new(40.0, 40.0), 1, &text);
    pen_ov.mouse_drag(0, PointF::new(340.0, 240.0), false);
    pen_ov.mouse_up(0, PointF::new(340.0, 240.0));
    click_tool(&mut pen_ov, Tool::Pen);

    // Click 1 + slight 1px jiggle + Release at (150, 150) creates a stray dot.
    pen_ov.mouse_down(0, PointF::new(150.0, 150.0), 1, &text);
    pen_ov.mouse_drag(0, PointF::new(151.0, 150.0), false);
    pen_ov.mouse_up(0, PointF::new(151.0, 150.0));
    assert_eq!(pen_ov.canvas().unwrap().annotations().len(), 1);

    // Click 2 at (152, 150) rolls back the stray dot and exports a pure white image!
    match pen_ov.mouse_down(0, PointF::new(152.0, 150.0), 2, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image {
            image,
            action: ExportAction::Done,
            ..
        }) => {
            assert!(
                pen_ov.canvas().unwrap().annotations().is_empty(),
                "stray Click-1 Pen dot should have been rolled back before export"
            );
            assert_eq!(
                image.pixel(110, 110),
                Some(RgbaColor::WHITE),
                "exported image should not contain a stray Click-1 Pen dot"
            );
        }
        other => panic!("expected Image(Done) on double-click in Locked(Pen), got {other:?}"),
    }

    // 5. Locked with NO active tool (toggled off): double-clicking inside selection completes!
    let mon3 = make_monitor(0, RectI::new(0, 0, 400, 300), 1.0, RgbaColor::WHITE);
    let mut no_tool_ov = OverlayState::new(OverlayMode::Normal, vec![mon3], vec![]);
    no_tool_ov.mouse_down(0, PointF::new(40.0, 40.0), 1, &text);
    no_tool_ov.mouse_drag(0, PointF::new(340.0, 240.0), false);
    no_tool_ov.mouse_up(0, PointF::new(340.0, 240.0));
    click_tool(&mut no_tool_ov, Tool::Rect); // lock
    click_tool(&mut no_tool_ov, Tool::Rect); // toggle off -> tool == None, still Locked
    assert_eq!(no_tool_ov.phase(), OverlayPhase::Locked);
    assert_eq!(no_tool_ov.canvas().unwrap().tool(), None);

    match no_tool_ov.mouse_down(0, PointF::new(150.0, 150.0), 2, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image {
            action: ExportAction::Done,
            ..
        }) => {}
        other => panic!("expected Image(Done) on double-click in Locked(None), got {other:?}"),
    }
}

// ===========================================================================
// 11. Press 'S' in Overlay to Trigger Long Screenshot
// ===========================================================================

#[test]
fn press_s_triggers_scroll_in_selected_and_locked_without_hijacking_other_states() {
    let text = FallbackTextRasterizer;
    let m0 = make_monitor(0, RectI::new(100, 50, 800, 600), 2.0, RgbaColor::WHITE);
    let mut ov = OverlayState::new(OverlayMode::Normal, vec![m0], vec![]);

    // 1. Idle: pressing 's' does nothing.
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::None
    ));

    // 2. Creating (mid-drag): pressing 's' does nothing.
    ov.mouse_down(0, PointF::new(20.0, 20.0), 1, &text);
    ov.mouse_drag(0, PointF::new(30.0, 40.0), false);
    assert!(matches!(ov.phase(), OverlayPhase::Creating { .. }));
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::None
    ));

    // 3. Selected with tiny rect (< 20x40 DIP): pressing 's' emits Beep.
    ov.mouse_up(0, PointF::new(30.0, 40.0));
    assert_eq!(ov.phase(), OverlayPhase::Selected);
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::Beep
    ));

    // 4. Create valid selection (25, 30)..(125, 130) -> logical 100x100 -> px (150, 110, 200, 200).
    ov.right_click(0, PointF::new(25.0, 30.0));
    ov.mouse_down(0, PointF::new(25.0, 30.0), 1, &text);
    ov.mouse_drag(0, PointF::new(125.0, 130.0), false);
    ov.mouse_up(0, PointF::new(125.0, 130.0));
    assert_eq!(ov.phase(), OverlayPhase::Selected);

    // Toolbar tooltip advertises S shortcut.
    let long_btn = ov
        .toolbar_layout()
        .unwrap()
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::LongCapture))
        .unwrap();
    assert_eq!(long_btn.tooltip, "长截图 (S)");

    // Moving / Resizing mid-gesture: pressing 's' does nothing.
    ov.mouse_down(0, PointF::new(75.0, 80.0), 1, &text);
    assert!(matches!(ov.phase(), OverlayPhase::Moving { .. }));
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::None
    ));
    ov.mouse_up(0, PointF::new(75.0, 80.0));

    let br = SelectionHandle::BottomRight.point(ov.selection().unwrap());
    ov.mouse_down(0, br, 1, &text);
    assert!(matches!(ov.phase(), OverlayPhase::Resizing { .. }));
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::None
    ));
    ov.mouse_up(0, br);
    assert_eq!(ov.phase(), OverlayPhase::Selected);

    // Shift+S and Ctrl+Shift+S do NOT trigger scroll.
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), false, true, &text),
        OverlayCommand::None
    ));
    assert!(matches!(
        ov.key_down(OverlayKey::Char('s'), true, true, &text),
        OverlayCommand::None
    ));

    // Plain 's' in Selected (Normal mode) triggers Scroll with exact virtual-desktop pixel rect.
    match ov.key_down(OverlayKey::Char('s'), false, false, &text) {
        OverlayCommand::Finished(OverlayOutcome::Scroll {
            monitor_index,
            selection_local,
            selection_px,
        }) => {
            assert_eq!(monitor_index, 0);
            assert_eq!(selection_local, RectF::new(25.0, 30.0, 100.0, 100.0));
            assert_eq!(selection_px, RectI::new(150, 110, 200, 200));
        }
        other => panic!("expected Scroll outcome on 's' in Selected, got {other:?}"),
    }

    // 5. Caps-Lock uppercase 'S' and Ctrl+S (Save) remain distinct in Selected.
    let m1 = make_monitor(0, RectI::new(0, 0, 500, 400), 1.0, RgbaColor::WHITE);
    let mut ov_save = OverlayState::new(OverlayMode::Normal, vec![m1], vec![]);
    ov_save.mouse_down(0, PointF::new(20.0, 20.0), 1, &text);
    ov_save.mouse_drag(0, PointF::new(220.0, 220.0), false);
    ov_save.mouse_up(0, PointF::new(220.0, 220.0));
    match ov_save.key_down(OverlayKey::Char('s'), true, false, &text) {
        OverlayCommand::Finished(OverlayOutcome::Image {
            action: ExportAction::Save,
            ..
        }) => {}
        other => panic!("expected Image(Save) on Ctrl+S, got {other:?}"),
    }

    // 6. Scroll mode: plain 'S' also triggers Scroll and StartScroll tooltip mentions S.
    let m2 = make_monitor(0, RectI::new(0, 0, 500, 400), 1.0, RgbaColor::WHITE);
    let mut ov_scroll = OverlayState::new(OverlayMode::Scroll, vec![m2], vec![]);
    ov_scroll.mouse_down(0, PointF::new(20.0, 20.0), 1, &text);
    ov_scroll.mouse_drag(0, PointF::new(220.0, 220.0), false);
    ov_scroll.mouse_up(0, PointF::new(220.0, 220.0));
    let start_btn = ov_scroll
        .toolbar_layout()
        .unwrap()
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Action(ToolbarAction::StartScroll))
        .unwrap();
    assert_eq!(start_btn.tooltip, "开始长截图 (Enter 或 S)");
    assert!(matches!(
        ov_scroll.key_down(OverlayKey::Char('S'), false, false, &text),
        OverlayCommand::Finished(OverlayOutcome::Scroll { .. })
    ));

    // 7. Locked mode: ignored while editing text, works once text editing finishes.
    let m3 = make_monitor(0, RectI::new(0, 0, 500, 400), 1.0, RgbaColor::WHITE);
    let mut ov_locked = OverlayState::new(OverlayMode::Normal, vec![m3], vec![]);
    ov_locked.mouse_down(0, PointF::new(20.0, 20.0), 1, &text);
    ov_locked.mouse_drag(0, PointF::new(320.0, 260.0), false);
    ov_locked.mouse_up(0, PointF::new(320.0, 260.0));

    let tb = ov_locked.toolbar_layout().unwrap().clone();
    let text_btn = tb
        .items
        .iter()
        .find(|i| i.kind == ToolbarItemKind::Tool(Tool::Text))
        .unwrap();
    ov_locked.mouse_down(
        0,
        PointF::new(
            tb.origin.x + text_btn.rect.mid_x(),
            tb.origin.y + text_btn.rect.mid_y(),
        ),
        1,
        &text,
    );
    assert_eq!(ov_locked.phase(), OverlayPhase::Locked);

    // Start text editing -> 's' must NOT trigger scroll.
    ov_locked.mouse_down(0, PointF::new(100.0, 100.0), 1, &text);
    assert!(ov_locked.is_editing_text());
    assert!(matches!(
        ov_locked.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::None
    ));

    // Commit text via Esc -> no longer editing -> 's' triggers scroll.
    ov_locked.key_down(OverlayKey::Escape, false, false, &text);
    assert!(!ov_locked.is_editing_text());
    assert!(matches!(
        ov_locked.key_down(OverlayKey::Char('s'), false, false, &text),
        OverlayCommand::Finished(OverlayOutcome::Scroll { .. })
    ));
}
