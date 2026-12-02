use gds::service::image::{
    PixelRect,
    ops::{RasterOp, SpotlightShape, StrokeStyle},
};

use super::{
    AnnotationId, AnnotationItem, AnnotationKind, BLUR_RADIUS_RANGE, CORNER_RADIUS_RANGE,
    FONT_SIZE_RANGE, HIGHLIGHTER_WIDTH_RANGE, MARKER_DIAMETER_RANGE, MOSAIC_BLOCK_SIZE_RANGE,
    RgbaColor, STROKE_WIDTH_RANGE, ShapeFillMode, SpatialTransformOp, TextBackdrop,
    measure_text_rect,
};
use crate::shared::geometry::{Point2, Rect2};

fn sample_rect_item(id: u64, rect: Rect2) -> AnnotationItem {
    AnnotationItem {
        id: AnnotationId(id),
        kind: AnnotationKind::Rect {
            rect,
            stroke: RgbaColor::RED,
            stroke_width: 3.0,
            fill_mode: ShapeFillMode::Outline,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    }
}

fn sample_text_item(id: u64, position: Point2, content: &str, font_size: f32) -> AnnotationItem {
    AnnotationItem {
        id: AnnotationId(id),
        kind: AnnotationKind::Text {
            family: "sans-serif".into(),
            position,
            content: content.to_owned(),
            color: RgbaColor::BLUE,
            font_size,
            backdrop: TextBackdrop::Plain,
        },
    }
}

fn approx_rect(a: Rect2, b: Rect2, tol: f32) -> bool {
    (a.x - b.x).abs() <= tol
        && (a.y - b.y).abs() <= tol
        && (a.width - b.width).abs() <= tol
        && (a.height - b.height).abs() <= tol
}

#[test]
fn spatial_transforms_preserve_group_identities_and_keep_text_upright() {
    let rect = sample_rect_item(1, Rect2::new(10.0, 20.0, 40.0, 15.0));
    let arrow = AnnotationItem {
        id: AnnotationId(2),
        kind: AnnotationKind::Arrow {
            start: Point2::new(12.0, 18.0),
            end: Point2::new(70.0, 50.0),
            color: RgbaColor::GREEN,
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Solid,
        },
    };
    let text = sample_text_item(3, Point2::new(25.0, 30.0), "Hello 世界\nLine 2", 20.0);
    let orig_text_bounds = text.visual_bounds();

    // RotateCw -> RotateCcw returns exact geometry (on 200x100 -> 100x200 -> 200x100).
    let cw_rect = rect.apply_spatial_transform(SpatialTransformOp::RotateCw, 200, 100);
    assert_eq!(cw_rect.visual_bounds(), Rect2::new(65.0, 10.0, 15.0, 40.0));
    assert_eq!(
        cw_rect.apply_spatial_transform(SpatialTransformOp::RotateCcw, 100, 200),
        rect
    );

    let cw_text = text.apply_spatial_transform(SpatialTransformOp::RotateCw, 200, 100);
    let cw_text_bounds = cw_text.visual_bounds();
    assert!((cw_text_bounds.width - orig_text_bounds.width).abs() < 1e-3);
    assert!((cw_text_bounds.height - orig_text_bounds.height).abs() < 1e-3);
    let roundtrip_ccw = cw_text.apply_spatial_transform(SpatialTransformOp::RotateCcw, 100, 200);
    assert!(approx_rect(
        roundtrip_ccw.visual_bounds(),
        orig_text_bounds,
        1e-3
    ));

    // RotateCw^4 == identity for rect, arrow, and text.
    let r1 = text.apply_spatial_transform(SpatialTransformOp::RotateCw, 200, 100);
    let r2 = r1.apply_spatial_transform(SpatialTransformOp::RotateCw, 100, 200);
    let r3 = r2.apply_spatial_transform(SpatialTransformOp::RotateCw, 200, 100);
    let r4 = r3.apply_spatial_transform(SpatialTransformOp::RotateCw, 100, 200);
    assert!(approx_rect(r4.visual_bounds(), orig_text_bounds, 1e-3));

    // FlipH^2 == id and FlipV^2 == id.
    let fh1 = arrow.apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 100);
    let fh2 = fh1.apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 100);
    assert_eq!(fh2, arrow);

    let tf_h = text
        .apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 100)
        .apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 100);
    assert!(approx_rect(tf_h.visual_bounds(), orig_text_bounds, 1e-3));

    let tf_v = text
        .apply_spatial_transform(SpatialTransformOp::FlipVertical, 200, 100)
        .apply_spatial_transform(SpatialTransformOp::FlipVertical, 200, 100);
    assert!(approx_rect(tf_v.visual_bounds(), orig_text_bounds, 1e-3));
}

#[test]
fn apply_crop_keeps_signed_partial_geometry_and_rejects_missed_diagonal_lines() {
    let crop = PixelRect::new(50, 50, 100, 100);

    // Crossing rect shifts into negative coordinates cleanly for SVG viewBox clipping.
    let crossing_rect = sample_rect_item(1, Rect2::new(20.0, 60.0, 50.0, 40.0));
    let cropped_rect = crossing_rect
        .apply_crop(crop)
        .expect("crossing rect retained");
    assert_eq!(
        cropped_rect.visual_bounds(),
        Rect2::new(-30.0, 10.0, 50.0, 40.0)
    );

    // Crossing mosaic clamps cleanly to PixelRect on rasterization.
    let crossing_mosaic = AnnotationItem {
        id: AnnotationId(2),
        kind: AnnotationKind::Mosaic {
            region: Rect2::new(20.0, 60.0, 50.0, 40.0),
            block_size: 10,
        },
    };
    let cropped_mosaic = crossing_mosaic
        .apply_crop(crop)
        .expect("crossing mosaic retained");
    assert!(cropped_mosaic.to_raster_op(100, 100).is_some());

    // Diagonal line whose AABB touches [50..150, 50..150] while the line stays far in top-left.
    let distant_diagonal = AnnotationItem {
        id: AnnotationId(3),
        kind: AnnotationKind::Line {
            start: Point2::new(0.0, 120.0),
            end: Point2::new(120.0, 0.0),
            color: RgbaColor::RED,
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        },
    };
    assert_eq!(
        distant_diagonal.apply_crop(PixelRect::new(80, 80, 50, 50)),
        None
    );

    // Diagonal line passing directly through the crop is retained with exact translated coords.
    let crossing_line = AnnotationItem {
        id: AnnotationId(4),
        kind: AnnotationKind::Line {
            start: Point2::new(0.0, 100.0),
            end: Point2::new(200.0, 100.0),
            color: RgbaColor::RED,
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        },
    };
    let kept_line = crossing_line.apply_crop(crop).expect("crossing line kept");
    assert_eq!(
        kept_line.kind,
        AnnotationKind::Line {
            start: Point2::new(-50.0, 50.0),
            end: Point2::new(150.0, 50.0),
            color: RgbaColor::RED,
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        }
    );

    // Wide text is wider than narrow text.
    let narrow = measure_text_rect(Point2::new(10.0, 10.0), "iiii", 24.0, "sans-serif");
    let wide = measure_text_rect(Point2::new(10.0, 10.0), "WWWW", 24.0, "sans-serif");
    assert!(narrow.width < wide.width);
}

#[test]
fn brush_annotation_supports_transforms_crop_and_style_updates() {
    let stroke = AnnotationItem {
        id: AnnotationId(7),
        kind: AnnotationKind::Brush {
            points: vec![
                Point2::new(10.0, 10.0),
                Point2::new(10.0, 140.0),
                Point2::new(140.0, 140.0),
            ],
            color: RgbaColor::RED,
            stroke_width: 4.0,
        },
    };
    assert_eq!(stroke.visual_bounds(), Rect2::new(10.0, 10.0, 130.0, 130.0));
    assert_eq!(stroke.color(), Some(RgbaColor::RED));
    assert_eq!(stroke.stroke_width(), Some(4.0));

    let recolored = stroke
        .with_color(RgbaColor::BLUE)
        .and_then(|item| item.with_stroke_width(8.0))
        .expect("brush supports color and stroke width");
    assert_eq!(recolored.color(), Some(RgbaColor::BLUE));
    assert_eq!(recolored.stroke_width(), Some(8.0));

    // Spatial transforms preserve involutions exactly.
    let roundtrip = stroke
        .apply_spatial_transform(SpatialTransformOp::RotateCw, 200, 150)
        .apply_spatial_transform(SpatialTransformOp::RotateCcw, 150, 200);
    assert_eq!(roundtrip, stroke);
    let flipped = stroke
        .apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 150)
        .apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 150);
    assert_eq!(flipped, stroke);

    // Crop inside the hollow L-corner misses every segment even though the AABB overlaps it.
    assert_eq!(stroke.apply_crop(PixelRect::new(50, 50, 60, 60)), None);
    // Crop intersecting the vertical leg keeps the stroke with shifted signed coordinates.
    let kept = stroke
        .apply_crop(PixelRect::new(0, 50, 40, 40))
        .expect("crossing brush stroke retained");
    assert_eq!(kept.visual_bounds(), Rect2::new(10.0, -40.0, 130.0, 130.0));
}

#[test]
fn highlighter_spotlight_and_styled_shapes_preserve_d4_involutions() {
    let highlighter = AnnotationItem {
        id: AnnotationId(10),
        kind: AnnotationKind::Highlighter {
            points: vec![Point2::new(15.0, 20.0), Point2::new(90.0, 45.0)],
            color: RgbaColor::AMBER,
            stroke_width: 22.0,
            opacity: 0.48,
        },
    };
    let spotlight = AnnotationItem {
        id: AnnotationId(11),
        kind: AnnotationKind::Spotlight {
            region: Rect2::new(30.0, 20.0, 60.0, 40.0),
            shape: SpotlightShape::Rect,
            corner_radius: 10.0,
            dim_opacity: 140,
        },
    };

    for item in [&highlighter, &spotlight] {
        let roundtrip = item
            .apply_spatial_transform(SpatialTransformOp::RotateCw, 200, 120)
            .apply_spatial_transform(SpatialTransformOp::RotateCcw, 120, 200);
        assert_eq!(&roundtrip, item);
        let flip_h = item
            .apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 120)
            .apply_spatial_transform(SpatialTransformOp::FlipHorizontal, 200, 120);
        assert_eq!(&flip_h, item);
        let flip_v = item
            .apply_spatial_transform(SpatialTransformOp::FlipVertical, 200, 120)
            .apply_spatial_transform(SpatialTransformOp::FlipVertical, 200, 120);
        assert_eq!(&flip_v, item);
    }

    let pill_text = sample_text_item(12, Point2::new(20.0, 20.0), "Tag", 20.0)
        .with_text_backdrop(TextBackdrop::Pill)
        .expect("text supports backdrop");
    let plain_text = sample_text_item(12, Point2::new(20.0, 20.0), "Tag", 20.0);
    assert!(pill_text.dirty_bounds().width > plain_text.dirty_bounds().width);
}

#[test]
fn apply_scale_scales_coordinates_clamps_metrics_and_guards_invalid_factors() {
    let rect = AnnotationItem {
        id: AnnotationId(20),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(10.0, 20.0, 40.0, 30.0),
            stroke: RgbaColor::RED,
            stroke_width: 4.0,
            fill_mode: ShapeFillMode::Outline,
            stroke_style: StrokeStyle::Dashed,
            corner_radius: 6.0,
        },
    };
    let scaled_rect = rect.apply_scale(2.0, 0.5);
    assert_eq!(
        scaled_rect.visual_bounds(),
        Rect2::new(20.0, 10.0, 80.0, 15.0)
    );
    // Geometric mean uniform scale = sqrt(2.0 * 0.5) = 1.0 keeps stroke & radius unchanged.
    assert_eq!(scaled_rect.stroke_width(), Some(4.0));
    assert_eq!(scaled_rect.corner_radius(), Some(6.0));

    let doubled_rect = rect.apply_scale(2.0, 2.0);
    assert_eq!(doubled_rect.stroke_width(), Some(8.0));
    assert_eq!(doubled_rect.corner_radius(), Some(12.0));

    // Extreme scale factors clamp metrics into documented ranges without overflowing.
    let huge_rect = rect.apply_scale(100.0, 100.0);
    assert_eq!(huge_rect.stroke_width(), Some(*STROKE_WIDTH_RANGE.end()));
    assert_eq!(huge_rect.corner_radius(), Some(*CORNER_RADIUS_RANGE.end()));

    let tiny_rect = rect.apply_scale(0.01, 0.01);
    assert_eq!(tiny_rect.stroke_width(), Some(*STROKE_WIDTH_RANGE.start()));
    assert!((tiny_rect.corner_radius().expect("scaled corner radius") - 0.06).abs() < 1e-4);

    // Highlighter, Number, Text, Mosaic, Blur, and Spotlight scale and clamp properly.
    let highlighter = AnnotationItem {
        id: AnnotationId(21),
        kind: AnnotationKind::Highlighter {
            points: vec![Point2::new(10.0, 20.0), Point2::new(30.0, 40.0)],
            color: RgbaColor::AMBER,
            stroke_width: 20.0,
            opacity: 0.48,
        },
    };
    assert_eq!(
        highlighter.apply_scale(10.0, 10.0).highlighter_width(),
        Some(*HIGHLIGHTER_WIDTH_RANGE.end())
    );

    let badge = AnnotationItem {
        id: AnnotationId(22),
        kind: AnnotationKind::Number {
            center: Point2::new(15.0, 25.0),
            number: 3,
            radius: 16.0,
            color: RgbaColor::BLUE,
        },
    };
    let scaled_badge = badge.apply_scale(2.0, 2.0);
    assert_eq!(scaled_badge.marker_diameter(), Some(64.0));
    assert_eq!(
        badge.apply_scale(20.0, 20.0).marker_diameter(),
        Some(*MARKER_DIAMETER_RANGE.end())
    );

    let text = sample_text_item(23, Point2::new(12.0, 18.0), "Hi", 20.0);
    assert_eq!(text.apply_scale(2.0, 2.0).font_size(), Some(40.0));
    assert_eq!(
        text.apply_scale(0.1, 0.1).font_size(),
        Some(*FONT_SIZE_RANGE.start())
    );

    let mosaic = AnnotationItem {
        id: AnnotationId(24),
        kind: AnnotationKind::Mosaic {
            region: Rect2::new(5.0, 10.0, 20.0, 30.0),
            block_size: 10,
        },
    };
    assert_eq!(mosaic.apply_scale(2.0, 2.0).mosaic_block_size(), Some(20));
    assert_eq!(
        mosaic.apply_scale(0.05, 0.05).mosaic_block_size(),
        Some(*MOSAIC_BLOCK_SIZE_RANGE.start())
    );

    let blur = AnnotationItem {
        id: AnnotationId(25),
        kind: AnnotationKind::GaussianBlur {
            region: Rect2::new(5.0, 10.0, 20.0, 30.0),
            radius: 8,
        },
    };
    assert_eq!(blur.apply_scale(2.0, 2.0).blur_radius(), Some(16));
    assert_eq!(
        blur.apply_scale(50.0, 50.0).blur_radius(),
        Some(*BLUR_RADIUS_RANGE.end())
    );

    // Non-finite or non-positive scale factors leave the annotation untouched.
    for (sx, sy) in [
        (0.0, 2.0),
        (2.0, 0.0),
        (-1.0, 1.0),
        (f32::NAN, 1.0),
        (1.0, f32::INFINITY),
        (f32::NEG_INFINITY, 1.0),
    ] {
        assert_eq!(rect.apply_scale(sx, sy), rect);
        assert_eq!(badge.apply_scale(sx, sy), badge);
    }
}

#[test]
fn solid_shape_omits_stroke_properties_and_zero_alpha_translucent_tint_stays_transparent() {
    let solid_rect = AnnotationItem {
        id: AnnotationId(30),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(20.0, 20.0, 40.0, 30.0),
            stroke: RgbaColor::RED,
            stroke_width: 24.0,
            fill_mode: ShapeFillMode::Solid,
            stroke_style: StrokeStyle::Dashed,
            corner_radius: 0.0,
        },
    };
    assert_eq!(solid_rect.stroke_width(), None);
    assert_eq!(solid_rect.stroke_style(), None);
    assert_eq!(solid_rect.with_stroke_width(8.0), None);
    assert_eq!(solid_rect.with_stroke_style(StrokeStyle::Dotted), None);
    // Solid shape dirty bounds include only the 3px AA margin, not 12px half-stroke.
    assert_eq!(
        solid_rect.dirty_bounds(),
        Rect2::new(17.0, 17.0, 46.0, 36.0)
    );

    let zero_alpha_tint = AnnotationItem {
        id: AnnotationId(31),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(10.0, 10.0, 30.0, 20.0),
            stroke: RgbaColor {
                r: 255,
                g: 0,
                b: 0,
                a: 0,
            },
            stroke_width: 3.0,
            fill_mode: ShapeFillMode::Translucent,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    };
    assert!(matches!(
        zero_alpha_tint.to_raster_op(100, 100),
        Some(RasterOp::Rect {
            fill: Some([255, 0, 0, 0]),
            ..
        })
    ));
}
