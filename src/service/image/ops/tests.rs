use image::{Rgba, RgbaImage};

use super::*;

fn solid_canvas(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(width, height, Rgba(color))
}

#[test]
fn gaussian_blur_avoids_dark_transparent_halo_and_preserves_uniform_regions() {
    // Pure red opaque square surrounded by transparent black `[0, 0, 0, 0]`.
    let mut img = solid_canvas(32, 32, [0, 0, 0, 0]);
    for y in 12..20 {
        for x in 12..20 {
            img.put_pixel(x, y, Rgba([220, 40, 20, 255]));
        }
    }

    apply_gaussian_blur(&mut img, PixelRect::new(8, 8, 16, 16), 3);

    // Unblurred border outside the region must remain transparent black.
    assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);

    // Feathered boundary pixels just outside the red square gain partial alpha while keeping pure red color.
    let edge = img.get_pixel(11, 16).0;
    assert!(
        edge[3] > 0 && edge[3] < 255,
        "edge pixel should feather: {edge:?}"
    );
    assert!(
        edge[0] >= 210 && edge[1] <= 45 && edge[2] <= 25,
        "straight RGB must not darken toward [0,0,0]: {edge:?}"
    );

    // Uniform opaque region must remain exact through 3-pass separable blur.
    let mut uniform = solid_canvas(24, 24, [120, 180, 240, 255]);
    apply_gaussian_blur(&mut uniform, PixelRect::new(2, 2, 20, 20), 6);
    assert_eq!(uniform.get_pixel(12, 12).0, [120, 180, 240, 255]);
}

#[test]
fn mosaic_alpha_weights_rgb_and_solid_fill_alpha_blends() {
    let mut img = solid_canvas(4, 4, [0, 0, 0, 0]);
    img.put_pixel(0, 0, Rgba([200, 100, 50, 255]));
    apply_mosaic(&mut img, PixelRect::new(0, 0, 2, 2), 2);
    // 1 opaque [200,100,50,255] + 3 transparent [0,0,0,0] -> straight RGB remains [200,100,50], alpha ~ 64.
    let p = img.get_pixel(1, 1).0;
    assert_eq!(p[0], 200);
    assert_eq!(p[1], 100);
    assert_eq!(p[2], 50);
    assert!(p[3] > 60 && p[3] < 68);

    // Fully transparent block stays `[0, 0, 0, 0]`.
    apply_mosaic(&mut img, PixelRect::new(2, 2, 2, 2), 2);
    assert_eq!(img.get_pixel(2, 2).0, [0, 0, 0, 0]);

    // Translucent solid fill source-over blends onto opaque white; zero-alpha is a no-op.
    let mut bg = solid_canvas(4, 4, [255, 255, 255, 255]);
    apply_solid_fill(&mut bg, PixelRect::new(1, 1, 2, 2), [0, 0, 255, 0]);
    assert_eq!(bg.get_pixel(1, 1).0, [255, 255, 255, 255]);
    apply_solid_fill(&mut bg, PixelRect::new(1, 1, 2, 2), [0, 0, 255, 128]);
    let blended = bg.get_pixel(1, 1).0;
    assert!(blended[0] > 115 && blended[0] < 140);
    assert!(blended[2] == 255);
    assert_eq!(blended[3], 255);
}

#[test]
fn composite_ops_renders_dirty_bbox_strips_xml_control_chars_and_handles_edge_geometries() {
    let mut canvas = solid_canvas(240, 200, [255, 255, 255, 255]);
    let ops = vec![
        // Negative width/height normalized into [160..200, 140..180].
        RasterOp::Rect {
            x: 200.0,
            y: 180.0,
            width: -40.0,
            height: -40.0,
            color: [255, 0, 0, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: Some([0, 200, 0, 255]),
        },
        // Short arrow stays bounded without backward overshoot.
        RasterOp::Arrow {
            start: [10.0, 100.0],
            end: [20.0, 100.0],
            color: [0, 0, 255, 255],
            stroke_width: 4.0,
            stroke_style: StrokeStyle::Solid,
        },
        // Degenerate zero-length and non-finite ops are safely skipped.
        RasterOp::Arrow {
            start: [50.0, 50.0],
            end: [50.0, 50.0],
            color: [0, 0, 0, 255],
            stroke_width: 4.0,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::Line {
            start: [f32::NAN, 10.0],
            end: [20.0, 10.0],
            color: [0, 0, 0, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        },
        // XML 1.0 control characters stripped from text cleanly.
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [20.0, 20.0],
            content: "OK\x00\x07\x1b!".to_owned(),
            font_size: 16.0,
            color: [10, 10, 10, 255],
            background: None,
            outline: None,
        },
        // Step badge with explicit transparent text alpha leaves badge fill visible cleanly.
        RasterOp::StepBadge {
            center: [120.0, 40.0],
            number: 1,
            radius: 12.0,
            fill: [255, 0, 0, 255],
            text_color: [255, 255, 255, 0],
        },
    ];

    composite_ops(&mut canvas, &ops).expect("composite ops with edge geometries");

    // Inside normalized green filled rect [160..200, 140..180].
    assert_eq!(canvas.get_pixel(180, 160).0, [0, 200, 0, 255]);
    // Step badge center has transparent text_color[3]=0 so red fill must show through unmasked.
    assert_eq!(canvas.get_pixel(120, 40).0, [255, 0, 0, 255]);
    // Area away from all ops remains untouched white.
    assert_eq!(canvas.get_pixel(230, 10).0, [255, 255, 255, 255]);
    // Area where degenerate NaN/zero-len arrow sat remains untouched white.
    assert_eq!(canvas.get_pixel(50, 50).0, [255, 255, 255, 255]);
}

#[test]
fn apply_transform_covers_crop_rotations_flips_and_validation() {
    let mut img = solid_canvas(4, 2, [0, 0, 0, 255]);
    img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    img.put_pixel(3, 1, Rgba([0, 255, 0, 255]));

    let rot180 = apply_transform(
        &img,
        &TransformSpec {
            rotation: OrthogonalRotation::Deg180,
            ..Default::default()
        },
    )
    .expect("rotate 180");
    assert_eq!(rot180.get_pixel(3, 1).0, [255, 0, 0, 255]);
    assert_eq!(rot180.get_pixel(0, 0).0, [0, 255, 0, 255]);

    let cropped = apply_transform(
        &img,
        &TransformSpec {
            crop: Some(PixelRect::new(0, 0, 2, 1)),
            rotation: OrthogonalRotation::Deg90,
            ..Default::default()
        },
    )
    .expect("crop + rotate 90");
    assert_eq!(cropped.dimensions(), (1, 2));

    assert!(
        apply_transform(
            &img,
            &TransformSpec {
                crop: Some(PixelRect::new(10, 10, 2, 2)),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        apply_transform(
            &img,
            &TransformSpec {
                resize: Some((0, 4)),
                ..Default::default()
            }
        )
        .is_err()
    );
}

fn textured_canvas(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let r = ((x * 7 + y * 3) % 256) as u8;
            let g = ((x * 5 + y * 11) % 256) as u8;
            let b = ((x * 13 + y * 17) % 256) as u8;
            let a = if (x + y) % 19 == 0 { 160 } else { 255 };
            img.put_pixel(x, y, Rgba([r, g, b, a]));
        }
    }
    img
}

fn point_in_rect(x: u32, y: u32, rect: PixelRect) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

fn assert_clipped_pixels_match(
    full: &RgbaImage,
    clipped: &RgbaImage,
    original: &RgbaImage,
    clip: PixelRect,
) {
    assert_eq!(full.dimensions(), clipped.dimensions());
    assert_eq!(original.dimensions(), clipped.dimensions());
    let (w, h) = clipped.dimensions();
    for y in 0..h {
        for x in 0..w {
            let actual = clipped.get_pixel(x, y).0;
            if point_in_rect(x, y, clip) {
                let expected = full.get_pixel(x, y).0;
                assert_eq!(
                    actual, expected,
                    "pixel ({x}, {y}) inside clip differed from unclipped composite"
                );
            } else {
                let untouched = original.get_pixel(x, y).0;
                assert_eq!(
                    actual, untouched,
                    "pixel ({x}, {y}) outside clip was unexpectedly modified"
                );
            }
        }
    }
}

fn stacked_clip_ops() -> Vec<RasterOp> {
    vec![
        // Pre-redaction vector shape strictly inside clip away from blur halo.
        RasterOp::Rect {
            x: 45.0,
            y: 35.0,
            width: 20.0,
            height: 15.0,
            color: [240, 60, 20, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: Some([40, 180, 90, 220]),
        },
        // Blur region straddling top and left edges of clip (30, 20).
        RasterOp::GaussianBlur {
            region: PixelRect::new(10, 10, 70, 55),
            radius: 3,
        },
        // Mosaic anchored at (68, 36) with 8x8 blocks straddling right (110) and bottom (90) edges.
        RasterOp::Mosaic {
            region: PixelRect::new(68, 36, 56, 64),
            block_size: 8,
        },
        // Translucent solid fill straddling left and bottom clip edges.
        RasterOp::SolidFill {
            region: PixelRect::new(20, 72, 35, 30),
            color: [20, 90, 210, 128],
        },
        // Stacked vector shapes crossing clip boundaries after redactions.
        RasterOp::Rect {
            x: 65.0,
            y: 55.0,
            width: -50.0,
            height: -40.0,
            color: [255, 220, 0, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: None,
        },
        RasterOp::Ellipse {
            x: 50.0,
            y: 35.0,
            width: 45.0,
            height: 35.0,
            color: [200, 30, 190, 255],
            stroke_width: 2.5,
            stroke_style: StrokeStyle::Solid,
            fill: Some([20, 140, 220, 100]),
        },
        RasterOp::Arrow {
            start: [55.0, 65.0],
            end: [128.0, 80.0],
            color: [255, 50, 50, 255],
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::Line {
            start: [40.0, 50.0],
            end: [95.0, 105.0],
            color: [10, 220, 180, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::Polyline {
            points: vec![[35.0, 25.0], [70.0, 85.0], [105.0, 45.0]],
            color: [250, 140, 10, 255],
            stroke_width: 2.0,
            opacity: 0.85,
            blend_mode: BlendMode::Normal,
        },
        RasterOp::StepBadge {
            center: [95.0, 75.0],
            number: 2,
            radius: 10.0,
            fill: [220, 20, 60, 255],
            text_color: [255, 255, 255, 255],
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [38.0, 28.0],
            content: "Hello\nClip".to_owned(),
            font_size: 14.0,
            color: [15, 15, 15, 255],
            background: None,
            outline: None,
        },
        // Completely off-clip vector op must not leak or expand clip.
        RasterOp::Rect {
            x: 0.0,
            y: 0.0,
            width: 14.0,
            height: 10.0,
            color: [255, 0, 255, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: Some([255, 0, 255, 255]),
        },
    ]
}

#[test]
fn measure_text_bounds_distinguishes_widths_multiline_cjk_and_rejects_blank() {
    assert_eq!(measure_text_bounds([10.0, 20.0], "", 16.0), None);
    assert_eq!(measure_text_bounds([10.0, 20.0], "   \n\t ", 16.0), None);
    assert_eq!(measure_text_bounds([f32::NAN, 20.0], "abc", 16.0), None);
    assert_eq!(
        measure_text_bounds([10.0, 20.0], "abc", f32::INFINITY),
        None
    );

    let narrow =
        measure_text_bounds([12.0, 24.0], "iiii", 20.0).expect("narrow text should produce bounds");
    let wide =
        measure_text_bounds([12.0, 24.0], "WWWW", 20.0).expect("wide text should produce bounds");
    assert!(
        narrow[2] < wide[2],
        "expected 'iiii' width ({}) < 'WWWW' width ({})",
        narrow[2],
        wide[2]
    );

    let single_line = measure_text_bounds([10.0, 15.0], "a", 18.0).expect("single line bounds");
    let multi_line = measure_text_bounds([10.0, 15.0], "a\nb", 18.0).expect("multiline bounds");
    assert!(
        multi_line[3] > single_line[3],
        "expected multiline height ({}) > single line height ({})",
        multi_line[3],
        single_line[3]
    );

    let cjk = measure_text_bounds([8.0, 16.0], "中文测试", 20.0).expect("CJK bounds");
    let cjk_single = measure_text_bounds([8.0, 16.0], "中", 20.0).expect("single CJK bounds");
    assert!(cjk[2] > cjk_single[2] && cjk[3] > 0.0);

    // Deterministic sandbox fallback metrics behave identically regardless of system fonts.
    let fb_narrow =
        crate::service::fonts::SvgFonts::fallback_text_bounds([12.0, 24.0], "iiii", 20.0);
    let fb_wide = crate::service::fonts::SvgFonts::fallback_text_bounds([12.0, 24.0], "WWWW", 20.0);
    assert!(fb_narrow[2] < fb_wide[2]);
    let fb_multi =
        crate::service::fonts::SvgFonts::fallback_text_bounds([10.0, 15.0], "a\nb", 20.0);
    let fb_trailing_nl =
        crate::service::fonts::SvgFonts::fallback_text_bounds([10.0, 15.0], "a\n", 20.0);
    assert_eq!(fb_multi[3], 2.0 * 20.0 * 1.25);
    assert_eq!(fb_trailing_nl[3], 2.0 * 20.0 * 1.25);
    let fb_cjk = crate::service::fonts::SvgFonts::fallback_text_bounds([0.0, 0.0], "中文", 20.0);
    assert_eq!(fb_cjk[2], 40.0);

    // Dirty bounds expand measure_text_bounds by 4.0 on all sides.
    let dirty = op_dirty_bounds(&RasterOp::Text {
        family: "sans-serif".into(),
        position: [12.0, 24.0],
        content: "WWWW".to_owned(),
        font_size: 20.0,
        color: [0, 0, 0, 255],
        background: None,
        outline: None,
    })
    .expect("text dirty bounds");
    assert_eq!(
        dirty,
        (
            wide[0] - 4.0,
            wide[1] - 4.0,
            wide[0] + wide[2] + 4.0,
            wide[1] + wide[3] + 4.0
        )
    );
}

#[test]
fn composite_ops_clipped_matches_unclipped_inside_clip_and_preserves_outside() {
    let original = textured_canvas(160, 120);
    let ops = stacked_clip_ops();
    let clip = PixelRect::new(30, 20, 80, 70);

    let mut full = original.clone();
    composite_ops(&mut full, &ops).expect("unclipped composite");

    let mut clipped = original.clone();
    composite_ops_clipped(&mut clipped, &ops, Some(clip)).expect("clipped composite");
    assert_clipped_pixels_match(&full, &clipped, &original, clip);

    let mut unclipped_via_none = original.clone();
    composite_ops_clipped(&mut unclipped_via_none, &ops, None).expect("none clip composite");
    assert_eq!(unclipped_via_none.as_raw(), full.as_raw());

    let mut outside_clip = original.clone();
    composite_ops_clipped(
        &mut outside_clip,
        &ops,
        Some(PixelRect::new(500, 500, 20, 20)),
    )
    .expect("empty clamped clip should succeed");
    assert_eq!(outside_clip.as_raw(), original.as_raw());
}

fn verify_slice_clip(base: &RgbaImage, full: &RgbaImage, ops: &[RasterOp], clip: PixelRect) {
    let mut clipped = base.clone();
    composite_ops_clipped(&mut clipped, ops, Some(clip)).expect("slice clip composite");
    assert_clipped_pixels_match(full, &clipped, base, clip);
}

#[test]
fn composite_ops_clipped_matches_unclipped_on_sliced_curves_and_text() {
    let base = textured_canvas(200, 140);
    let ops = vec![
        RasterOp::Ellipse {
            x: 20.0,
            y: 20.0,
            width: 80.0,
            height: 60.0,
            color: [220, 40, 40, 255],
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Solid,
            fill: None,
        },
        RasterOp::Line {
            start: [15.0, 95.0],
            end: [145.0, 35.0],
            color: [30, 160, 230, 255],
            stroke_width: 3.5,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [50.0, 50.0],
            content: "iiii vs WWWW\n中文多行标注".to_owned(),
            font_size: 20.0,
            color: [10, 10, 10, 255],
            background: None,
            outline: None,
        },
    ];
    let mut full = base.clone();
    composite_ops(&mut full, &ops).expect("full vector composite");

    // 1px vertical strip slicing diagonally across Line, Ellipse arc, and Text glyphs.
    verify_slice_clip(&base, &full, &ops, PixelRect::new(63, 20, 1, 80));
    // Sub-region slicing across curved Ellipse edge, diagonal Line, and mid-glyph Text.
    verify_slice_clip(&base, &full, &ops, PixelRect::new(60, 45, 45, 35));
}

#[test]
fn polyline_renders_single_dot_straight_segment_and_smooth_curve_with_exact_clip_parity() {
    let base = solid_canvas(120, 100, [255, 255, 255, 255]);
    let ops = vec![
        // Single-point brush tap renders a filled circular dot.
        RasterOp::Polyline {
            points: vec![[20.0, 20.0]],
            color: [239, 68, 68, 255],
            stroke_width: 8.0,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
        },
        // Two-point stroke renders a straight round-capped segment.
        RasterOp::Polyline {
            points: vec![[40.0, 20.0], [100.0, 20.0]],
            color: [34, 197, 94, 255],
            stroke_width: 4.0,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
        },
        // Multi-point freehand curve stays smooth and matches clipped rendering bit-for-bit.
        RasterOp::Polyline {
            points: vec![[15.0, 60.0], [45.0, 40.0], [75.0, 80.0], [105.0, 55.0]],
            color: [59, 130, 246, 255],
            stroke_width: 5.0,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
        },
    ];

    let mut full = base.clone();
    composite_ops(&mut full, &ops).expect("brush polylines composite");

    assert_eq!(full.get_pixel(20, 20).0, [239, 68, 68, 255]);
    assert_eq!(full.get_pixel(70, 20).0, [34, 197, 94, 255]);
    assert_eq!(full.get_pixel(15, 60).0, [59, 130, 246, 255]);
    assert_eq!(full.get_pixel(105, 55).0, [59, 130, 246, 255]);
    assert_eq!(full.get_pixel(5, 5).0, [255, 255, 255, 255]);

    verify_slice_clip(&base, &full, &ops, PixelRect::new(35, 35, 50, 45));
}

#[test]
fn multiply_highlighter_preserves_black_text_and_matches_clipped_rendering() {
    let mut base = solid_canvas(120, 60, [255, 255, 255, 255]);
    for y in 20..40 {
        for x in 45..65 {
            base.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    let ops = vec![RasterOp::Polyline {
        points: vec![[15.0, 30.0], [105.0, 30.0]],
        color: [255, 230, 0, 255],
        stroke_width: 24.0,
        opacity: 0.5,
        blend_mode: BlendMode::Multiply,
    }];

    let mut full = base.clone();
    composite_ops(&mut full, &ops).expect("multiply highlighter composite");

    // White background becomes yellow-tinted under yellow multiply highlight.
    let tinted = full.get_pixel(25, 30).0;
    assert_eq!(tinted[0], 255);
    assert!(
        tinted[1] > 235 && tinted[2] < 160,
        "expected yellow tint: {tinted:?}"
    );
    // Pure black pixels stay pure black under multiply blending (text stays crisp).
    assert_eq!(full.get_pixel(55, 30).0, [0, 0, 0, 255]);

    verify_slice_clip(&base, &full, &ops, PixelRect::new(35, 10, 45, 40));
}

#[test]
fn spotlight_dims_outside_and_preserves_cutout_with_exact_clip_parity() {
    let base = textured_canvas(140, 100);
    let rect_ops = vec![RasterOp::Spotlight {
        shape: SpotlightShape::Rect,
        x: 35.0,
        y: 25.0,
        width: 60.0,
        height: 45.0,
        corner_radius: 10.0,
        dim_color: [0, 0, 0, 140],
    }];
    let mut full_rect = base.clone();
    composite_ops(&mut full_rect, &rect_ops).expect("rect spotlight");
    // Center of cutout stays untouched; far corner is dimmed.
    assert_eq!(full_rect.get_pixel(65, 45).0, base.get_pixel(65, 45).0);
    assert_ne!(full_rect.get_pixel(5, 5).0, base.get_pixel(5, 5).0);
    verify_slice_clip(&base, &full_rect, &rect_ops, PixelRect::new(20, 15, 55, 65));
    verify_slice_clip(&base, &full_rect, &rect_ops, PixelRect::new(0, 0, 25, 25));

    let ellipse_ops = vec![RasterOp::Spotlight {
        shape: SpotlightShape::Ellipse,
        x: 30.0,
        y: 20.0,
        width: 80.0,
        height: 60.0,
        corner_radius: 0.0,
        dim_color: [0, 0, 0, 160],
    }];
    let mut full_ellipse = base.clone();
    composite_ops(&mut full_ellipse, &ellipse_ops).expect("ellipse spotlight");
    assert_eq!(full_ellipse.get_pixel(70, 50).0, base.get_pixel(70, 50).0);
    assert_ne!(full_ellipse.get_pixel(32, 22).0, base.get_pixel(32, 22).0);
    verify_slice_clip(
        &base,
        &full_ellipse,
        &ellipse_ops,
        PixelRect::new(25, 18, 60, 50),
    );

    // Multiple consecutive spotlights share ONE dim scrim and keep ALL cutouts bright.
    let multi_ops = vec![
        RasterOp::Spotlight {
            shape: SpotlightShape::Rect,
            x: 15.0,
            y: 15.0,
            width: 40.0,
            height: 30.0,
            corner_radius: 6.0,
            dim_color: [0, 0, 0, 140],
        },
        RasterOp::Spotlight {
            shape: SpotlightShape::Ellipse,
            x: 45.0,
            y: 35.0,
            width: 55.0,
            height: 45.0,
            corner_radius: 0.0,
            dim_color: [0, 0, 0, 140],
        },
    ];
    let mut full_multi = base.clone();
    composite_ops(&mut full_multi, &multi_ops).expect("multi spotlight");
    // Both cutouts and their overlap remain untouched; outside is dimmed exactly ONCE (matches single spotlight!).
    assert_eq!(full_multi.get_pixel(30, 30).0, base.get_pixel(30, 30).0);
    assert_eq!(full_multi.get_pixel(75, 58).0, base.get_pixel(75, 58).0);
    assert_eq!(full_multi.get_pixel(5, 5).0, full_rect.get_pixel(5, 5).0);
    verify_slice_clip(
        &base,
        &full_multi,
        &multi_ops,
        PixelRect::new(20, 20, 70, 55),
    );
    verify_slice_clip(
        &base,
        &full_multi,
        &multi_ops,
        PixelRect::new(45, 30, 15, 25),
    );
}

#[test]
fn styled_shapes_and_text_backdrop_render_with_exact_clip_parity() {
    let base = textured_canvas(180, 120);
    let ops = vec![
        RasterOp::Rect {
            x: 12.0,
            y: 12.0,
            width: 52.0,
            height: 36.0,
            color: [0, 0, 0, 0],
            stroke_width: 0.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 10.0,
            fill: Some([239, 68, 68, 255]),
        },
        RasterOp::Rect {
            x: 78.0,
            y: 12.0,
            width: 58.0,
            height: 36.0,
            color: [59, 130, 246, 255],
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Dashed,
            corner_radius: 8.0,
            fill: Some([59, 130, 246, 64]),
        },
        RasterOp::Line {
            start: [14.0, 62.0],
            end: [140.0, 62.0],
            color: [34, 197, 94, 255],
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Dotted,
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [20.0, 74.0],
            content: "Pill Badge".to_owned(),
            font_size: 16.0,
            color: [255, 255, 255, 255],
            background: Some([239, 68, 68, 255]),
            outline: None,
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [110.0, 74.0],
            content: "Outline".to_owned(),
            font_size: 16.0,
            color: [255, 255, 255, 255],
            background: None,
            outline: Some(([17, 24, 39, 255], 3.0)),
        },
    ];
    let mut full = base.clone();
    composite_ops(&mut full, &ops).expect("styled shapes and text");
    // Fill-only rounded rect has solid red interior and untouched rounded corner tip.
    assert_eq!(full.get_pixel(38, 30).0, [239, 68, 68, 255]);
    assert_eq!(full.get_pixel(12, 12).0, base.get_pixel(12, 12).0);
    verify_slice_clip(&base, &full, &ops, PixelRect::new(20, 10, 120, 95));
}

#[test]
fn validate_resize_dimensions_enforces_zero_edge_and_byte_budget() {
    assert!(matches!(
        validate_resize_dimensions(0, 16),
        Err(Error::UnsupportedOperation(_))
    ));
    assert!(matches!(
        validate_resize_dimensions(16, 0),
        Err(Error::UnsupportedOperation(_))
    ));
    assert!(matches!(
        validate_resize_dimensions(MAX_RESIZE_EDGE_PX + 1, 1),
        Err(Error::DimensionsTooLarge {
            width,
            height: 1,
            max_edge,
        }) if width == MAX_RESIZE_EDGE_PX + 1 && max_edge == MAX_RESIZE_EDGE_PX
    ));
    assert!(matches!(
        validate_resize_dimensions(1, MAX_RESIZE_EDGE_PX + 1),
        Err(Error::DimensionsTooLarge {
            width: 1,
            height,
            max_edge,
        }) if height == MAX_RESIZE_EDGE_PX + 1 && max_edge == MAX_RESIZE_EDGE_PX
    ));
    assert!(matches!(
        validate_resize_dimensions(20_000, 20_000),
        Err(Error::TooLarge {
            limit_bytes,
            actual_bytes: 1_600_000_000,
        }) if limit_bytes == MAX_RESIZE_RGBA_BYTES
    ));
    assert!(validate_resize_dimensions(16_384, 16_384).is_ok());
    assert!(validate_resize_dimensions(MAX_RESIZE_EDGE_PX, 8_192).is_ok());

    let img = solid_canvas(4, 2, [10, 20, 30, 255]);
    assert!(matches!(
        apply_transform(
            &img,
            &TransformSpec {
                resize: Some((0, 4)),
                ..Default::default()
            }
        ),
        Err(Error::UnsupportedOperation(_))
    ));
    assert!(matches!(
        apply_transform(
            &img,
            &TransformSpec {
                resize: Some((MAX_RESIZE_EDGE_PX + 1, 4)),
                ..Default::default()
            }
        ),
        Err(Error::DimensionsTooLarge {
            max_edge,
            ..
        }) if max_edge == MAX_RESIZE_EDGE_PX
    ));
    assert!(matches!(
        apply_transform(
            &img,
            &TransformSpec {
                resize: Some((20_000, 20_000)),
                ..Default::default()
            }
        ),
        Err(Error::TooLarge {
            limit_bytes,
            actual_bytes: 1_600_000_000,
        }) if limit_bytes == MAX_RESIZE_RGBA_BYTES
    ));
}

#[test]
fn spotlight_mask_guard_dashed_linecap_parity_and_transparent_multiply_noop() {
    // Spotlight mask guard rejects allocations exceeding the byte cap without aborting.
    assert!(matches!(
        svg::allocate_spotlight_mask(20_000, 20_000),
        Err(Error::TooLarge { .. })
    ));
    assert!(matches!(
        svg::allocate_spotlight_mask(u32::MAX, u32::MAX),
        Err(Error::TooLarge { .. })
    ));
    let small_mask = svg::allocate_spotlight_mask(16, 8).expect("small spotlight mask");
    assert_eq!(small_mask.len(), 128);
    assert!(small_mask.iter().all(|&b| b == 0));

    // Dashed Line and Arrow emit `stroke-linecap="butt"`, while Solid and Dotted keep `"round"`.
    for (style, expected_cap) in [
        (StrokeStyle::Solid, "stroke-linecap=\"round\""),
        (StrokeStyle::Dashed, "stroke-linecap=\"butt\""),
        (StrokeStyle::Dotted, "stroke-linecap=\"round\""),
    ] {
        let mut line_svg = String::new();
        svg::append_svg_op(
            &mut line_svg,
            &RasterOp::Line {
                start: [10.0, 20.0],
                end: [110.0, 20.0],
                color: [220, 40, 40, 255],
                stroke_width: 4.0,
                stroke_style: style,
            },
        );
        assert!(
            line_svg.contains(expected_cap),
            "Line ({style:?}) expected {expected_cap} in {line_svg}"
        );

        let mut arrow_svg = String::new();
        svg::append_svg_op(
            &mut arrow_svg,
            &RasterOp::Arrow {
                start: [10.0, 50.0],
                end: [110.0, 50.0],
                color: [40, 120, 220, 255],
                stroke_width: 4.0,
                stroke_style: style,
            },
        );
        assert!(
            arrow_svg.contains(expected_cap),
            "Arrow ({style:?}) expected {expected_cap} in {arrow_svg}"
        );
    }

    // Rendered dashed Line & Arrow keep crisp butt gaps and exact clipped parity.
    let base = solid_canvas(140, 80, [255, 255, 255, 255]);
    let dashed_ops = vec![
        RasterOp::Line {
            start: [10.0, 20.0],
            end: [110.0, 20.0],
            color: [220, 40, 40, 255],
            stroke_width: 4.0,
            stroke_style: StrokeStyle::Dashed,
        },
        RasterOp::Arrow {
            start: [10.0, 50.0],
            end: [110.0, 50.0],
            color: [40, 120, 220, 255],
            stroke_width: 4.0,
            stroke_style: StrokeStyle::Dashed,
        },
    ];
    let mut full = base.clone();
    composite_ops(&mut full, &dashed_ops).expect("dashed line and arrow composite");
    // Dash 1 spans x=[10, 22]; gap 1 spans x=[22, 30] (butt caps leave x=23 untouched white).
    assert_eq!(full.get_pixel(16, 20).0, [220, 40, 40, 255]);
    assert_eq!(full.get_pixel(23, 20).0, [255, 255, 255, 255]);
    assert_eq!(full.get_pixel(16, 50).0, [40, 120, 220, 255]);
    assert_eq!(full.get_pixel(23, 50).0, [255, 255, 255, 255]);
    verify_slice_clip(&base, &full, &dashed_ops, PixelRect::new(15, 10, 80, 55));

    // Zero-alpha or non-positive-opacity Multiply polylines short-circuit without altering pixels.
    let mut untouched = textured_canvas(40, 30);
    let expected = untouched.clone();
    let noop_ops = vec![
        RasterOp::Polyline {
            points: vec![[5.0, 10.0], [35.0, 20.0]],
            color: [255, 230, 0, 0],
            stroke_width: 12.0,
            opacity: 0.7,
            blend_mode: BlendMode::Multiply,
        },
        RasterOp::Polyline {
            points: vec![[5.0, 10.0], [35.0, 20.0]],
            color: [255, 230, 0, 255],
            stroke_width: 12.0,
            opacity: 0.0,
            blend_mode: BlendMode::Multiply,
        },
        RasterOp::Polyline {
            points: vec![[5.0, 10.0], [35.0, 20.0]],
            color: [255, 230, 0, 255],
            stroke_width: 12.0,
            opacity: -0.25,
            blend_mode: BlendMode::Multiply,
        },
    ];
    composite_ops(&mut untouched, &noop_ops).expect("zero-alpha multiply polyline noop");
    assert_eq!(untouched.as_raw(), expected.as_raw());
}

#[test]
fn clipped_r2_dragged_arrow_under_blur_and_mosaic_matches_full_composite() {
    let base = textured_canvas(480, 360);
    let scene = |start: [f32; 2], end: [f32; 2]| {
        vec![
            RasterOp::Rect {
                x: 24.0,
                y: 20.0,
                width: 110.0,
                height: 55.0,
                color: [230, 60, 40, 255],
                stroke_width: 3.0,
                stroke_style: StrokeStyle::Solid,
                corner_radius: 0.0,
                fill: Some([40, 170, 110, 180]),
            },
            RasterOp::Arrow {
                start,
                end,
                color: [255, 40, 40, 255],
                stroke_width: 5.0,
                stroke_style: StrokeStyle::Solid,
            },
            RasterOp::GaussianBlur {
                region: PixelRect::new(100, 70, 110, 80),
                radius: 4,
            },
            RasterOp::Mosaic {
                region: PixelRect::new(237, 113, 103, 87),
                block_size: 11,
            },
            RasterOp::Text {
                family: "sans-serif".into(),
                position: [130.0, 160.0],
                content: "iiii vs WWWW\n中文多行标注".to_owned(),
                font_size: 20.0,
                color: [15, 20, 25, 255],
                background: None,
                outline: None,
            },
        ]
    };
    let prev_ops = scene([35.0, 95.0], [360.0, 155.0]);
    let curr_ops = scene([45.0, 120.0], [355.0, 185.0]);

    let mut prefix = base.clone();
    composite_ops(&mut prefix, &curr_ops[..1]).expect("prefix composite");
    let mut work = base.clone();
    composite_ops(&mut work, &prev_ops).expect("previous frame composite");
    let mut full_curr = base.clone();
    composite_ops(&mut full_curr, &curr_ops).expect("full current frame composite");

    let dirty = PixelRect::new(20, 56, 354, 170);
    for y in dirty.y..dirty.bottom() {
        for x in dirty.x..dirty.right() {
            work.put_pixel(x, y, *prefix.get_pixel(x, y));
        }
    }
    composite_ops_clipped(&mut work, &curr_ops[1..], Some(dirty)).expect("clipped R2 drag");
    assert_eq!(work.as_raw(), full_curr.as_raw());
}

#[test]
fn measure_text_bounds_tightly_contains_rendered_glyph_pixels() {
    let bg = [255, 255, 255, 255];
    for (content, font_size) in [
        ("iiii", 24.0),
        ("WWWW", 24.0),
        ("iiii vs WWWW\n中文多行标注", 24.0),
    ] {
        let pos = [30.0, 40.0];
        let bounds = measure_text_bounds(pos, content, font_size).expect("text bounds");
        let mut canvas = solid_canvas(640, 240, bg);
        composite_ops(
            &mut canvas,
            &[RasterOp::Text {
                family: "sans-serif".into(),
                position: pos,
                content: content.to_owned(),
                font_size,
                color: [10, 10, 10, 255],
                background: None,
                outline: None,
            }],
        )
        .expect("composite text");
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                if canvas.get_pixel(x, y).0 != bg {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x + 1);
                    max_y = max_y.max(y + 1);
                }
            }
        }
        if min_x < max_x && min_y < max_y {
            let tol = 2.0;
            let (rx, ry, rw, rh) = (
                min_x as f32,
                min_y as f32,
                (max_x - min_x) as f32,
                (max_y - min_y) as f32,
            );
            assert!(rx >= bounds[0] - tol && ry >= bounds[1] - tol);
            assert!(
                rx + rw <= bounds[0] + bounds[2] + tol && ry + rh <= bounds[1] + bounds[3] + tol
            );
            assert!((bounds[2] - rw).abs() <= 4.0 && (bounds[3] - rh).abs() <= font_size * 0.55);
        }
    }
}

fn poison_rect(image: &mut RgbaImage, rect: PixelRect, color: [u8; 4]) {
    let Some(clamped) = rect.clamp_to(image.width(), image.height()) else {
        return;
    };
    for y in clamped.y..clamped.bottom() {
        for x in clamped.x..clamped.right() {
            image.put_pixel(x, y, Rgba(color));
        }
    }
}

fn restore_rect(dst: &mut RgbaImage, src: &RgbaImage, rect: PixelRect) {
    let Some(clamped) = rect.clamp_to(dst.width().min(src.width()), dst.height().min(src.height()))
    else {
        return;
    };
    let dst_stride = dst.width() as usize * 4;
    let src_stride = src.width() as usize * 4;
    let x_byte = clamped.x as usize * 4;
    let row_bytes = clamped.width as usize * 4;
    let dst_raw: &mut [u8] = dst.as_mut();
    let src_raw = src.as_raw();
    for row in clamped.y as usize..clamped.bottom() as usize {
        let dst_off = row * dst_stride + x_byte;
        let src_off = row * src_stride + x_byte;
        dst_raw[dst_off..dst_off + row_bytes]
            .copy_from_slice(&src_raw[src_off..src_off + row_bytes]);
    }
}

fn assert_clip_list_parity(
    base: &RgbaImage,
    prefix: &RgbaImage,
    full: &RgbaImage,
    suffix_ops: &[RasterOp],
    clips: &[(&str, PixelRect)],
) {
    let (w, h) = base.dimensions();
    assert_eq!(prefix.dimensions(), (w, h));
    assert_eq!(full.dimensions(), (w, h));

    let mut errors = Vec::new();
    for &(label, clip) in clips {
        let mut work = prefix.clone();
        poison_rect(&mut work, clip, [255, 0, 255, 255]);
        restore_rect(&mut work, prefix, clip);
        composite_ops_clipped(&mut work, suffix_ops, Some(clip))
            .expect("clipped composite should succeed");

        let clamped = clip.clamp_to(w, h);
        let mut inside_mismatches = 0usize;
        let mut outside_mismatches = 0usize;
        for y in 0..h {
            for x in 0..w {
                let actual = work.get_pixel(x, y).0;
                if clamped.is_some_and(|c| point_in_rect(x, y, c)) {
                    if actual != full.get_pixel(x, y).0 {
                        inside_mismatches += 1;
                    }
                } else if actual != prefix.get_pixel(x, y).0 {
                    outside_mismatches += 1;
                }
            }
        }
        if inside_mismatches > 0 || outside_mismatches > 0 {
            errors.push(format!(
                "[{label}] clip={clip:?} inside={inside_mismatches} outside={outside_mismatches}"
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "{} clip(s) differed:\n{}",
        errors.len(),
        errors.join("\n")
    );
}

fn rich_torture_scene_ops() -> Vec<RasterOp> {
    vec![
        RasterOp::Rect {
            x: 24.0,
            y: 20.0,
            width: 220.0,
            height: 150.0,
            color: [230, 60, 40, 255],
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: Some([40, 170, 110, 180]),
        },
        RasterOp::Arrow {
            start: [30.0, 108.0],
            end: [395.0, 175.0],
            color: [255, 40, 40, 255],
            stroke_width: 5.0,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::GaussianBlur {
            region: PixelRect::new(100, 70, 110, 80),
            radius: 4,
        },
        RasterOp::Mosaic {
            region: PixelRect::new(237, 113, 103, 87),
            block_size: 11,
        },
        RasterOp::SolidFill {
            region: PixelRect::new(52, 185, 115, 75),
            color: [20, 100, 230, 140],
        },
        RasterOp::Ellipse {
            x: 80.0,
            y: 195.0,
            width: 150.0,
            height: 95.0,
            color: [200, 30, 190, 255],
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Solid,
            fill: Some([250, 200, 40, 90]),
        },
        RasterOp::Line {
            start: [45.0, 275.0],
            end: [320.0, 315.0],
            color: [10, 210, 175, 255],
            stroke_width: 3.5,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::Arrow {
            start: [195.0, 270.0],
            end: [345.0, 235.0],
            color: [30, 80, 240, 255],
            stroke_width: 4.5,
            stroke_style: StrokeStyle::Solid,
        },
        RasterOp::Rect {
            x: 215.0,
            y: 325.0,
            width: -70.0,
            height: -45.0,
            color: [10, 150, 40, 255],
            stroke_width: 2.5,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: None,
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [260.0, 245.0],
            content: "iiii vs WWWW\n中文多行标注".to_owned(),
            font_size: 22.0,
            color: [18, 22, 28, 255],
            background: None,
            outline: None,
        },
        RasterOp::Rect {
            x: 420.0,
            y: 10.0,
            width: 40.0,
            height: 30.0,
            color: [255, 0, 128, 255],
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            fill: Some([255, 0, 128, 200]),
        },
    ]
}

#[test]
fn clipped_vs_full_pixel_parity_torture_across_redactions_and_edges() {
    let base = textured_canvas(480, 360);
    let ops = rich_torture_scene_ops();

    let mut full = base.clone();
    composite_ops(&mut full, &ops).expect("full composite should succeed");

    let mut unclipped_none = base.clone();
    composite_ops_clipped(&mut unclipped_none, &ops, None).expect("None clip should succeed");
    assert_eq!(unclipped_none.as_raw(), full.as_raw());

    let mut prefix = base.clone();
    composite_ops(&mut prefix, &ops[..2]).expect("prefix composite should succeed");
    let suffix = &ops[2..];

    let clips = [
        ("mosaic_unaligned_blocks", PixelRect::new(242, 118, 96, 80)),
        ("mosaic_interior_seam", PixelRect::new(253, 130, 19, 17)),
        ("blur_top_left_halo", PixelRect::new(94, 65, 30, 40)),
        ("blur_bottom_right_halo", PixelRect::new(105, 80, 112, 76)),
        (
            "vectors_ellipse_arrowhead_and_text",
            PixelRect::new(68, 188, 355, 145),
        ),
        ("ellipse_top_arc_slice", PixelRect::new(72, 220, 165, 65)),
        ("1px_wide_ellipse_strip", PixelRect::new(112, 190, 1, 110)),
        ("text_between_lines", PixelRect::new(250, 271, 180, 45)),
        (
            "mid_glyph_text_baseline_slice",
            PixelRect::new(265, 258, 130, 32),
        ),
        ("1px_wide_text_strip", PixelRect::new(295, 240, 1, 70)),
        ("arrowhead_only", PixelRect::new(332, 224, 24, 24)),
        ("1px_mosaic_cell", PixelRect::new(250, 132, 1, 1)),
        ("1px_blur_interior", PixelRect::new(150, 100, 1, 1)),
        ("1px_wide_rect_line_strip", PixelRect::new(190, 270, 1, 60)),
        ("partially_off_canvas", PixelRect::new(320, 220, 300, 300)),
        ("completely_off_canvas", PixelRect::new(500, 400, 40, 40)),
        ("zero_width_clip", PixelRect::new(100, 100, 0, 20)),
    ];
    assert_clip_list_parity(&base, &prefix, &full, suffix, &clips);
}

#[test]
fn clipped_vs_full_pixel_parity_covers_highlighter_spotlight_and_styled_annotations() {
    let base = textured_canvas(360, 240);
    let ops = vec![
        RasterOp::Polyline {
            points: vec![[30.0, 40.0], [120.0, 75.0], [230.0, 45.0], [310.0, 95.0]],
            color: [245, 196, 15, 255],
            stroke_width: 24.0,
            opacity: 0.55,
            blend_mode: BlendMode::Multiply,
        },
        RasterOp::Spotlight {
            shape: SpotlightShape::Rect,
            x: 85.0,
            y: 55.0,
            width: 140.0,
            height: 95.0,
            corner_radius: 14.0,
            dim_color: [0, 0, 0, 140],
        },
        RasterOp::Spotlight {
            shape: SpotlightShape::Ellipse,
            x: 185.0,
            y: 85.0,
            width: 120.0,
            height: 85.0,
            corner_radius: 0.0,
            dim_color: [0, 0, 0, 140],
        },
        RasterOp::Rect {
            x: 40.0,
            y: 120.0,
            width: 115.0,
            height: 75.0,
            color: [59, 130, 246, 255],
            stroke_width: 3.5,
            stroke_style: StrokeStyle::Dashed,
            corner_radius: 12.0,
            fill: Some([59, 130, 246, 70]),
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [170.0, 135.0],
            content: "Pill 标签\nOutline".to_owned(),
            font_size: 20.0,
            color: [255, 255, 255, 255],
            background: Some([239, 68, 68, 255]),
            outline: None,
        },
        RasterOp::Text {
            family: "sans-serif".into(),
            position: [60.0, 20.0],
            content: "Outlined 描边".to_owned(),
            font_size: 18.0,
            color: [255, 255, 255, 255],
            background: None,
            outline: Some(([17, 24, 39, 255], 3.0)),
        },
    ];

    let mut full = base.clone();
    composite_ops(&mut full, &ops).expect("full styled composite");

    let clips = [
        (
            "highlighter_multiply_slice",
            PixelRect::new(70, 30, 120, 70),
        ),
        ("spotlight_cutout_corner", PixelRect::new(75, 45, 45, 45)),
        ("spotlight_outside_strip", PixelRect::new(0, 0, 60, 240)),
        ("1px_spotlight_seam", PixelRect::new(85, 40, 1, 130)),
        (
            "dashed_rounded_rect_and_pill",
            PixelRect::new(90, 110, 160, 95),
        ),
    ];
    assert_clip_list_parity(&base, &base, &full, &ops, &clips);
}
