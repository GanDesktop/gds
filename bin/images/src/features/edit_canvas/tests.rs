use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gds::service::image::{
    PixelRect,
    decode::DecodedImage,
    metadata::{EditableFields, ExifSummary, MetadataBundle, TechnicalFacts},
    ops::{OrthogonalRotation, SpotlightShape, StrokeStyle, apply_transform},
    source::{Format, MemoryOrigin, Origin},
};
use image::{Rgba, RgbaImage, imageops};

use super::{
    ActiveInteraction, CoalesceKey, CropAspect, EditCommand, EditHistory, FinishOutcome,
    HandleKind, HitTarget, HoverTarget, MAX_UNDO_DEPTH, PointerDownInput, PointerModifiers,
    PointerMoveOutcome, PropertyValue, ReorderOp, ResizeModifiers, SelectionSet, ShapeFillMode,
    TextBackdrop, ToolFsm, ToolMode, crop_drag_rect, handles_for_item, hit_test_canvas,
    hit_test_cycle_stack, hover_test_canvas, marquee_hits, reorder_annotations,
    resize_item_with_handle, translate_group,
};
use crate::{
    entities::document::{
        AnnotationId, AnnotationItem, AnnotationKind, DocumentState, RgbaColor, SpatialTransformOp,
    },
    shared::geometry::{Point2, Rect2},
};

fn dummy_document(width: u32, height: u32) -> DocumentState {
    let mut rgba = RgbaImage::new(width, height);
    rgba.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    let decoded = DecodedImage {
        origin: Origin::Memory {
            kind: MemoryOrigin::Clipboard,
            bytes: Arc::from([]),
            format_hint: Some(Format::Png),
        },
        format: Format::Png,
        rgba: Arc::new(rgba),
        metadata: MetadataBundle {
            technical: TechnicalFacts {
                format: Format::Png,
                width,
                height,
                file_bytes: Some(0),
                color_type: "Rgba8".to_owned(),
                has_alpha: true,
                orientation: 1,
                icc_profile_name: None,
                has_icc_profile: false,
                has_embedded_thumbnail: false,
                frame_count: None,
            },
            exif: ExifSummary::default(),
            editable: EditableFields::default(),
            raw_exif: None,
            raw_icc: None,
        },
        was_color_managed: false,
        is_preview_downscaled: false,
        source_bytes: Arc::from([]),
    };
    DocumentState::from_decoded(decoded)
}

fn push_n_flips(doc: &mut DocumentState, history: &mut EditHistory, count: usize) {
    for _ in 0..count {
        let cmd = EditCommand::build_spatial_transform(SpatialTransformOp::FlipHorizontal, doc);
        history.apply(cmd, doc);
    }
}

fn count_undos(doc: &mut DocumentState, history: &mut EditHistory) -> usize {
    let mut n = 0;
    while history.undo(doc) {
        n += 1;
    }
    n
}

fn rect_item(id: u64, rect: Rect2, color: RgbaColor, fill_mode: ShapeFillMode) -> AnnotationItem {
    AnnotationItem {
        id: AnnotationId(id),
        kind: AnnotationKind::Rect {
            rect,
            stroke: color,
            stroke_width: 4.0,
            fill_mode,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    }
}

fn text_item(id: u64, pos: [f32; 2], content: &str, font_size: f32) -> AnnotationItem {
    AnnotationItem {
        id: AnnotationId(id),
        kind: AnnotationKind::Text {
            family: "sans-serif".into(),
            position: Point2::new(pos[0], pos[1]),
            content: content.to_owned(),
            color: RgbaColor::BLUE,
            font_size,
            backdrop: TextBackdrop::Plain,
        },
    }
}

#[test]
fn edit_history_preserves_annotations_across_transforms_and_crop_undo() {
    let mut doc = dummy_document(200, 120);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();

    let inside = rect_item(
        1,
        Rect2::new(30.0, 30.0, 40.0, 30.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let crossing = rect_item(
        2,
        Rect2::new(10.0, 40.0, 30.0, 20.0),
        RgbaColor::GREEN,
        ShapeFillMode::Outline,
    );
    let outside = rect_item(
        3,
        Rect2::new(140.0, 80.0, 30.0, 20.0),
        RgbaColor::BLUE,
        ShapeFillMode::Outline,
    );
    let label = text_item(4, [40.0, 45.0], "Keep me", 18.0);
    history.apply(
        EditCommand::AddAnnotations(Arc::from([inside, crossing, outside, label])),
        &mut doc,
    );
    doc.next_annotation_id = 5;
    fsm.selection = SelectionSet::from_ids([AnnotationId(1), AnnotationId(3)]);

    fsm.apply_spatial_transform(SpatialTransformOp::RotateCw, &mut doc, &mut history);
    assert_eq!(doc.transform.spec.rotation, OrthogonalRotation::Deg90);
    assert_eq!(doc.output_dimensions(), (120, 200));
    assert_eq!(doc.annotations.len(), 4);
    assert_eq!(
        doc.annotations[0].visual_bounds(),
        Rect2::new(60.0, 30.0, 30.0, 40.0)
    );

    assert!(history.undo(&mut doc));
    assert_eq!(doc.output_dimensions(), (200, 120));
    assert_eq!(
        doc.annotations[0].visual_bounds(),
        Rect2::new(30.0, 30.0, 40.0, 30.0)
    );

    // Crop [20..120, 20..100] excludes `outside` while keeping `inside`, `crossing`, `label`.
    fsm.set_tool(ToolMode::Crop, &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(20.0, 20.0),
            img_pt: Point2::new(20.0, 20.0),
            scale: 1.0,
            modifiers: PointerModifiers::default(),
            click_count: 1,
        },
    );
    fsm.on_pointer_move(
        &doc,
        Point2::new(120.0, 100.0),
        Point2::new(120.0, 100.0),
        PointerModifiers::default(),
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::CropStaged(PixelRect::new(20, 20, 100, 80))
    );
    fsm.selection = SelectionSet::from_ids([AnnotationId(1), AnnotationId(3)]);
    assert!(fsm.apply_staged_crop(&mut doc, &mut history));
    assert_eq!(doc.output_dimensions(), (100, 80));
    assert_eq!(doc.annotations.len(), 3);
    assert!(!fsm.selection.contains(AnnotationId(3)));

    // Undo crop restores all 4 annotations including the cropped-out item.
    assert!(history.undo(&mut doc));
    assert_eq!(doc.output_dimensions(), (200, 120));
    assert_eq!(doc.annotations.len(), 4);

    // 4 clockwise rotations return to identity and clear dirty flag.
    let mut clean_doc = dummy_document(40, 20);
    let mut rot_history = EditHistory::default();
    let mut rot_fsm = ToolFsm::default();
    rot_fsm.apply_spatial_transform(
        SpatialTransformOp::RotateCw,
        &mut clean_doc,
        &mut rot_history,
    );
    rot_fsm.apply_spatial_transform(
        SpatialTransformOp::RotateCw,
        &mut clean_doc,
        &mut rot_history,
    );
    rot_fsm.apply_spatial_transform(
        SpatialTransformOp::RotateCw,
        &mut clean_doc,
        &mut rot_history,
    );
    rot_fsm.apply_spatial_transform(
        SpatialTransformOp::RotateCw,
        &mut clean_doc,
        &mut rot_history,
    );
    assert!(!clean_doc.has_unbaked_ops());
    assert!(!clean_doc.is_dirty());
}

#[test]
fn tool_fsm_drag_rejects_off_canvas_arrows_and_preserves_annotation_ids() {
    let mut doc = dummy_document(120, 90);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();

    fsm.set_tool(ToolMode::Arrow, &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(-50.0, 10.0),
            img_pt: Point2::new(-50.0, 10.0),
            scale: 1.0,
            modifiers: PointerModifiers::default(),
            click_count: 1,
        },
    );
    fsm.on_pointer_move(
        &doc,
        Point2::new(-10.0, 70.0),
        Point2::new(-10.0, 70.0),
        PointerModifiers::default(),
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::None
    );
    assert_eq!(doc.next_annotation_id, 1);

    fsm.set_tool(ToolMode::Line, &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(-20.0, 45.0),
            img_pt: Point2::new(-20.0, 45.0),
            scale: 1.0,
            modifiers: PointerModifiers::default(),
            click_count: 1,
        },
    );
    fsm.on_pointer_move(
        &doc,
        Point2::new(60.0, 45.0),
        Point2::new(60.0, 45.0),
        PointerModifiers::default(),
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(doc.next_annotation_id, 2);
    assert_eq!(fsm.tool, ToolMode::Line);
    assert_eq!(fsm.selection.primary(), Some(AnnotationId(1)));
    assert_eq!(
        doc.annotations[0].kind,
        AnnotationKind::Line {
            start: Point2::new(-20.0, 45.0),
            end: Point2::new(60.0, 45.0),
            color: RgbaColor::RED,
            stroke_width: 3.0,
            stroke_style: StrokeStyle::Solid,
        }
    );
}

#[test]
fn edit_history_enforces_max_undo_depth() {
    let mut doc = dummy_document(10, 10);
    let mut history = EditHistory::default();
    push_n_flips(&mut doc, &mut history, MAX_UNDO_DEPTH + 10);
    assert_eq!(count_undos(&mut doc, &mut history), MAX_UNDO_DEPTH);
}

#[test]
fn hybrid_hit_testing_and_hover_obey_tool_and_screen_scale_rules() {
    let hollow = rect_item(
        1,
        Rect2::new(20.0, 20.0, 100.0, 80.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let nested_text = text_item(2, [45.0, 50.0], "Inner", 18.0);
    let mosaic = AnnotationItem {
        id: AnnotationId(3),
        kind: AnnotationKind::Mosaic {
            region: Rect2::new(140.0, 20.0, 60.0, 60.0),
            block_size: 10,
        },
    };
    let annotations = vec![hollow, nested_text, mosaic];
    let empty_sel = SelectionSet::empty();

    // Hollow interior passes through to nested text; blank interior in Rect mode misses hollow.
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &empty_sel,
            Point2::new(90.0, 75.0),
            ToolMode::Rect,
            1.0
        ),
        None
    );
    // Drawing over an existing stroke starts a new shape.
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &empty_sel,
            Point2::new(60.0, 20.0),
            ToolMode::Rect,
            1.0
        ),
        None
    );
    // Nested text inside hollow rect is directly clickable.
    let text_center = annotations[1].visual_bounds().center();
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &empty_sel,
            text_center,
            ToolMode::Pointer,
            1.0
        ),
        Some(HitTarget::Body {
            id: AnnotationId(2)
        })
    );

    // The pointer discovers redactions. Drawing tools pass through their interior and border.
    assert_eq!(
        hover_test_canvas(
            &annotations,
            &empty_sel,
            Point2::new(170.0, 50.0),
            ToolMode::Pointer,
            1.0
        ),
        HoverTarget::Body {
            id: AnnotationId(3),
            discover_redaction: true,
        }
    );
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &empty_sel,
            Point2::new(170.0, 50.0),
            ToolMode::Mosaic,
            1.0
        ),
        None
    );
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &empty_sel,
            Point2::new(140.0, 50.0),
            ToolMode::Mosaic,
            1.0
        ),
        None
    );
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &empty_sel,
            Point2::new(140.0, 50.0),
            ToolMode::Arrow,
            1.0
        ),
        None
    );

    // Single-selection handle priority wins over body and scales inversely with zoom.
    let sel_one = SelectionSet::single(AnnotationId(1));
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &sel_one,
            Point2::new(70.0, 20.0),
            ToolMode::Pointer,
            1.0
        ),
        Some(HitTarget::Handle {
            id: AnnotationId(1),
            handle: HandleKind::N,
        })
    );
    // At 4x zoom, 7.0/4.0 = 1.75px handle radius does not trigger 5px away from NW corner.
    assert_eq!(
        hit_test_canvas(
            &annotations,
            &sel_one,
            Point2::new(25.0, 20.0),
            ToolMode::Pointer,
            4.0
        ),
        Some(HitTarget::Body {
            id: AnnotationId(1)
        })
    );

    // Cycle stack collects top-to-bottom overlapping hits; marquee collects intersecting objects.
    let stack_rect = rect_item(
        4,
        Rect2::new(140.0, 20.0, 60.0, 60.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let stacked = vec![annotations[2].clone(), stack_rect];
    assert_eq!(
        hit_test_cycle_stack(&stacked, Point2::new(140.0, 50.0), 1.0),
        vec![AnnotationId(4), AnnotationId(3)]
    );
    // When lower overlapping Mosaic is already selected, hit_test_canvas keeps it draggable
    // instead of letting the unselected upper Rect shadow it, while Alt+Click stack stays ordered.
    let sel_lower = SelectionSet::single(AnnotationId(3));
    assert_eq!(
        hit_test_canvas(
            &stacked,
            &empty_sel,
            Point2::new(140.0, 35.0),
            ToolMode::Pointer,
            1.0
        ),
        Some(HitTarget::Body {
            id: AnnotationId(4)
        })
    );
    assert_eq!(
        hit_test_canvas(
            &stacked,
            &sel_lower,
            Point2::new(140.0, 35.0),
            ToolMode::Pointer,
            1.0
        ),
        Some(HitTarget::Body {
            id: AnnotationId(3)
        })
    );
    assert_eq!(
        hit_test_cycle_stack(&stacked, Point2::new(140.0, 35.0), 1.0),
        vec![AnnotationId(4), AnnotationId(3)]
    );
    assert_eq!(
        marquee_hits(&annotations, Rect2::new(15.0, 15.0, 40.0, 40.0)),
        vec![AnnotationId(1), AnnotationId(2)]
    );
}

#[test]
fn group_translation_preserves_off_canvas_geometry_and_handles_resize_correctly() {
    let left_rect = rect_item(
        1,
        Rect2::new(10.0, 20.0, 20.0, 20.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let right_rect = rect_item(
        2,
        Rect2::new(60.0, 20.0, 20.0, 20.0),
        RgbaColor::BLUE,
        ShapeFillMode::Outline,
    );
    let (moved, dx, dy) = translate_group(&[left_rect, right_rect], -50.0, 15.0, false);
    assert_eq!((dx, dy), (-50.0, 15.0));
    assert_eq!(moved[0].visual_bounds().x, -40.0);
    assert_eq!(moved[1].visual_bounds().x, 10.0);
    assert_eq!(
        moved[1].visual_bounds().x - moved[0].visual_bounds().right(),
        30.0
    );

    // Axis-flip across opposite corner when dragging Se past Nw, plus Shift 1:1 lock.
    let box_item = rect_item(
        3,
        Rect2::new(40.0, 40.0, 30.0, 20.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let flipped = resize_item_with_handle(
        &box_item,
        HandleKind::Se,
        Point2::new(10.0, 20.0),
        ResizeModifiers {
            shift: true,
            ctrl: false,
            alt: false,
        },
    );
    assert_eq!(flipped.visual_bounds(), Rect2::new(10.0, 10.0, 30.0, 30.0));

    // Line endpoint 15-degree snap.
    let line = AnnotationItem {
        id: AnnotationId(4),
        kind: AnnotationKind::Line {
            start: Point2::new(50.0, 50.0),
            end: Point2::new(100.0, 50.0),
            color: RgbaColor::RED,
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        },
    };
    let snapped = resize_item_with_handle(
        &line,
        HandleKind::LineEnd,
        Point2::new(90.0, 52.0),
        ResizeModifiers {
            shift: true,
            ctrl: false,
            alt: false,
        },
    );
    assert_eq!(
        snapped.kind,
        AnnotationKind::Line {
            start: Point2::new(50.0, 50.0),
            end: Point2::new(90.0, 50.0),
            color: RgbaColor::RED,
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
        }
    );

    // Mixed Latin/CJK multiline Text resize via Nw keeps Se corner stationary.
    let mixed_text = text_item(5, [60.0, 60.0], "iiii WWWW\n中文标注", 24.0);
    let orig_bounds = mixed_text.visual_bounds();
    let orig_se = Point2::new(orig_bounds.right(), orig_bounds.bottom());
    let resized_text = resize_item_with_handle(
        &mixed_text,
        HandleKind::Nw,
        Point2::new(20.0, 20.0),
        ResizeModifiers::default(),
    );
    let next_bounds = resized_text.visual_bounds();
    assert!((next_bounds.right() - orig_se.x).abs() < 0.25);
    assert!((next_bounds.bottom() - orig_se.y).abs() < 0.25);
    assert!(!handles_for_item(&resized_text).is_empty());
}

#[test]
fn reorder_annotations_preserves_multiselection_relative_order() {
    let items = vec![
        rect_item(
            1,
            Rect2::new(0.0, 0.0, 10.0, 10.0),
            RgbaColor::RED,
            ShapeFillMode::Outline,
        ),
        rect_item(
            2,
            Rect2::new(0.0, 0.0, 10.0, 10.0),
            RgbaColor::GREEN,
            ShapeFillMode::Outline,
        ),
        rect_item(
            3,
            Rect2::new(0.0, 0.0, 10.0, 10.0),
            RgbaColor::BLUE,
            ShapeFillMode::Outline,
        ),
        rect_item(
            4,
            Rect2::new(0.0, 0.0, 10.0, 10.0),
            RgbaColor::WHITE,
            ShapeFillMode::Outline,
        ),
        rect_item(
            5,
            Rect2::new(0.0, 0.0, 10.0, 10.0),
            RgbaColor::BLACK,
            ShapeFillMode::Outline,
        ),
    ];
    let sel = SelectionSet::from_ids([AnnotationId(2), AnnotationId(4)]);

    assert_eq!(
        reorder_annotations(&items, &sel, ReorderOp::BringForward),
        Some(vec![
            AnnotationId(1),
            AnnotationId(3),
            AnnotationId(2),
            AnnotationId(5),
            AnnotationId(4),
        ])
    );
    assert_eq!(
        reorder_annotations(&items, &sel, ReorderOp::SendToBack),
        Some(vec![
            AnnotationId(2),
            AnnotationId(4),
            AnnotationId(1),
            AnnotationId(3),
            AnnotationId(5),
        ])
    );

    let mut doc = dummy_document(100, 100);
    doc.annotations = items;
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm {
        selection: sel,
        ..Default::default()
    };
    assert!(fsm.reorder_selection(ReorderOp::BringToFront, &mut doc, &mut history));
    assert_eq!(
        doc.annotations.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![
            AnnotationId(1),
            AnnotationId(3),
            AnnotationId(5),
            AnnotationId(2),
            AnnotationId(4),
        ]
    );
    assert!(history.undo(&mut doc));
    assert_eq!(
        doc.annotations.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![
            AnnotationId(1),
            AnnotationId(2),
            AnnotationId(3),
            AnnotationId(4),
            AnnotationId(5),
        ]
    );
}

#[test]
fn history_coalescing_breaks_at_boundaries_and_merges_within_window() {
    let mut doc = dummy_document(100, 100);
    doc.annotations = vec![
        rect_item(
            1,
            Rect2::new(10.0, 10.0, 20.0, 20.0),
            RgbaColor::RED,
            ShapeFillMode::Outline,
        ),
        rect_item(
            2,
            Rect2::new(40.0, 40.0, 20.0, 20.0),
            RgbaColor::BLUE,
            ShapeFillMode::Outline,
        ),
    ];
    let mut history = EditHistory::default();
    let t0 = Instant::now();
    let key_a = CoalesceKey::KeyboardNudge { selection_hash: 11 };
    let key_b = CoalesceKey::KeyboardNudge { selection_hash: 22 };

    let step1 = doc.annotations[0].translated(1.0, 0.0);
    let step2 = step1.translated(1.0, 0.0);
    history.apply_coalesced_at(
        key_a,
        EditCommand::UpdateAnnotations {
            before: Arc::from([doc.annotations[0].clone()]),
            after: Arc::from([step1.clone()]),
        },
        &mut doc,
        t0,
    );
    history.apply_coalesced_at(
        key_a,
        EditCommand::UpdateAnnotations {
            before: Arc::from([step1.clone()]),
            after: Arc::from([step2.clone()]),
        },
        &mut doc,
        t0 + Duration::from_millis(200),
    );
    // Explicitly breaking coalesce (as when switching selection A -> B -> A) prevents merge.
    history.break_coalesce();
    let step3 = step2.translated(1.0, 0.0);
    history.apply_coalesced_at(
        key_a,
        EditCommand::UpdateAnnotations {
            before: Arc::from([step2]),
            after: Arc::from([step3.clone()]),
        },
        &mut doc,
        t0 + Duration::from_millis(300),
    );
    // Switching key breaks merge; exceeding 600ms also breaks merge.
    let step4 = doc.annotations[1].translated(0.0, 1.0);
    history.apply_coalesced_at(
        key_b,
        EditCommand::UpdateAnnotations {
            before: Arc::from([doc.annotations[1].clone()]),
            after: Arc::from([step4.clone()]),
        },
        &mut doc,
        t0 + Duration::from_millis(350),
    );
    let step5 = step4.translated(0.0, 1.0);
    history.apply_coalesced_at(
        key_b,
        EditCommand::UpdateAnnotations {
            before: Arc::from([step4]),
            after: Arc::from([step5]),
        },
        &mut doc,
        t0 + Duration::from_millis(1000),
    );

    assert_eq!(count_undos(&mut doc, &mut history), 4);
    assert_eq!(doc.annotations[0].visual_bounds().x, 10.0);
    assert_eq!(doc.annotations[1].visual_bounds().y, 40.0);
}

#[test]
fn text_draft_and_mixed_property_summary_keep_transactions_and_defaults_clean() {
    let mut doc = dummy_document(300, 200);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();

    let r1 = rect_item(
        1,
        Rect2::new(10.0, 10.0, 30.0, 30.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let m2 = AnnotationItem {
        id: AnnotationId(2),
        kind: AnnotationKind::Mosaic {
            region: Rect2::new(60.0, 10.0, 30.0, 30.0),
            block_size: 14,
        },
    };
    let r3 = rect_item(
        3,
        Rect2::new(110.0, 10.0, 30.0, 30.0),
        RgbaColor::BLUE,
        ShapeFillMode::Outline,
    );
    let t4 = text_item(4, [20.0, 80.0], "Original", 20.0);
    doc.annotations = vec![r1, m2, r3, t4];
    doc.next_annotation_id = 5;

    // Selecting items reads Mixed / Uniform / Unsupported without overwriting fsm.settings.
    let initial_settings = fsm.settings.clone();
    fsm.selection = SelectionSet::from_ids([AnnotationId(1), AnnotationId(2), AnnotationId(3)]);
    let summary = fsm
        .selection_style_summary(&doc.annotations)
        .expect("non-empty selection summary");
    assert_eq!(summary.count, 3);
    assert_eq!(summary.color, PropertyValue::Mixed);
    assert_eq!(summary.stroke_width, PropertyValue::Uniform(4.0));
    assert_eq!(summary.mosaic_block_size, PropertyValue::Uniform(14));
    assert_eq!(summary.font_size, PropertyValue::Unsupported);
    assert_eq!(fsm.settings, initial_settings);

    // Double-click / Enter text edit keeps content + color in a single cancelable/undoable draft.
    assert_eq!(
        fsm.begin_edit_existing_text(AnnotationId(4), &doc, &mut history),
        Some("Original".to_owned())
    );
    assert!(fsm.update_text_draft_content("Updated".to_owned()));
    fsm.apply_color(RgbaColor::GREEN, Some(&mut doc), &mut history);
    assert!(!history.can_undo());

    // Cancel discards both text edit and color edit cleanly.
    fsm.cancel_active(&mut history);
    assert_eq!(
        doc.annotations[3],
        text_item(4, [20.0, 80.0], "Original", 20.0)
    );
    assert!(!history.can_undo());

    assert_eq!(fsm.settings, initial_settings);

    // Re-open, change both text and color, commit -> 1 single undo restores both together.
    fsm.begin_edit_existing_text(AnnotationId(4), &doc, &mut history);
    fsm.apply_color(RgbaColor::AMBER, Some(&mut doc), &mut history);
    assert_eq!(
        fsm.commit_text_draft("Final\nLine 2", &mut doc, &mut history),
        FinishOutcome::Committed
    );
    assert!(history.undo(&mut doc));
    assert_eq!(
        doc.annotations[3],
        text_item(4, [20.0, 80.0], "Original", 20.0)
    );
    assert!(!history.undo(&mut doc));
}

#[test]
fn pointer_threshold_alt_drag_duplicate_and_safe_delete_behave_per_spec() {
    let mut doc = dummy_document(200, 200);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();
    doc.annotations = vec![rect_item(
        1,
        Rect2::new(20.0, 20.0, 40.0, 40.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    )];
    doc.next_annotation_id = 2;

    // Click under 3px threshold selects without creating history.
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(30.0, 20.0),
            img_pt: Point2::new(30.0, 20.0),
            scale: 1.0,
            modifiers: PointerModifiers::default(),
            click_count: 1,
        },
    );
    assert_eq!(
        fsm.on_pointer_move(
            &doc,
            Point2::new(31.5, 20.0),
            Point2::new(31.5, 20.0),
            PointerModifiers::default(),
        ),
        PointerMoveOutcome::None
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::SelectionChanged
    );
    assert_eq!(fsm.selection, SelectionSet::single(AnnotationId(1)));
    assert!(!history.can_undo());

    // Alt+Drag across 3px threshold enters DuplicatingMove and commits clone on release.
    let alt_mods = PointerModifiers {
        alt: true,
        ..Default::default()
    };
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(30.0, 20.0),
            img_pt: Point2::new(30.0, 20.0),
            scale: 1.0,
            modifiers: alt_mods,
            click_count: 1,
        },
    );
    assert!(matches!(
        fsm.on_pointer_move(
            &doc,
            Point2::new(50.0, 40.0),
            Point2::new(50.0, 40.0),
            alt_mods
        ),
        PointerMoveOutcome::NeedsTransientPreview {
            first_changed_idx: 1
        }
    ));
    assert!(matches!(
        fsm.interaction,
        ActiveInteraction::DuplicatingMove { .. }
    ));
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations.len(), 2);
    assert_eq!(fsm.selection, SelectionSet::single(AnnotationId(2)));

    // Ctrl+D duplicate and safe delete down to empty selection.
    assert_eq!(
        fsm.duplicate_selected(&mut doc, &mut history),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations.len(), 3);
    assert!(fsm.select_all(&doc, &mut history));
    assert_eq!(
        fsm.delete_selected_or_crop(&mut doc, &mut history),
        FinishOutcome::Committed
    );
    assert!(doc.annotations.is_empty());
    assert!(fsm.selection.is_empty());
    // Repeated Delete on empty selection is a strict no-op.
    assert_eq!(
        fsm.delete_selected_or_crop(&mut doc, &mut history),
        FinishOutcome::None
    );
}

#[test]
fn brush_tool_draws_freehand_strokes_dots_hit_tests_and_resizes() {
    let mut doc = dummy_document(320, 200);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();
    let none = PointerModifiers::default();

    fsm.set_tool(ToolMode::Brush, &mut history);
    assert!(ToolMode::Brush.is_configurable());
    fsm.apply_color(RgbaColor::GREEN, Some(&mut doc), &mut history);
    fsm.apply_stroke_width(6.0, Some(&mut doc), &mut history);

    // Freehand drag across 3 points with live transient preview.
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(20.0, 20.0),
            img_pt: Point2::new(20.0, 20.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    assert!(matches!(
        fsm.on_pointer_move(
            &doc,
            Point2::new(20.0, 100.0),
            Point2::new(20.0, 100.0),
            none
        ),
        PointerMoveOutcome::NeedsTransientPreview {
            first_changed_idx: 0
        }
    ));
    fsm.on_pointer_move(
        &doc,
        Point2::new(100.0, 100.0),
        Point2::new(100.0, 100.0),
        none,
    );
    let (_, preview) = fsm
        .transient_annotations(&doc)
        .expect("active brush produces transient preview");
    assert_eq!(preview.len(), 1);
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations.len(), 1);
    let brush_id = doc.annotations[0].id;
    assert_eq!(doc.annotations[0].color(), Some(RgbaColor::GREEN));
    assert_eq!(doc.annotations[0].stroke_width(), Some(6.0));

    // Single click without drag commits a dot.
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(200.0, 50.0),
            img_pt: Point2::new(200.0, 50.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations.len(), 2);
    let dot_id = doc.annotations[1].id;

    // Hit-test finds segments & dot accurately while ignoring hollow interior.
    assert_eq!(
        hit_test_canvas(
            &doc.annotations,
            &SelectionSet::empty(),
            Point2::new(20.0, 60.0),
            ToolMode::Pointer,
            1.0,
        ),
        Some(HitTarget::Body { id: brush_id })
    );
    assert_eq!(
        hit_test_canvas(
            &doc.annotations,
            &SelectionSet::empty(),
            Point2::new(75.0, 45.0),
            ToolMode::Pointer,
            1.0,
        ),
        None
    );
    assert_eq!(
        hit_test_canvas(
            &doc.annotations,
            &SelectionSet::empty(),
            Point2::new(200.0, 50.0),
            ToolMode::Pointer,
            1.0,
        ),
        Some(HitTarget::Body { id: dot_id })
    );

    // Marquee inside the empty corner misses the L-shaped stroke; marquee touching a leg hits.
    assert!(marquee_hits(&doc.annotations, Rect2::new(60.0, 30.0, 30.0, 30.0)).is_empty());
    assert_eq!(
        marquee_hits(&doc.annotations, Rect2::new(10.0, 50.0, 20.0, 20.0)),
        vec![brush_id]
    );

    // Resizing via SE handle scales points proportionally into the new bounds.
    let resized = resize_item_with_handle(
        &doc.annotations[0],
        HandleKind::Se,
        Point2::new(180.0, 180.0),
        ResizeModifiers::default(),
    );
    assert_eq!(
        resized.visual_bounds(),
        Rect2::new(20.0, 20.0, 160.0, 160.0)
    );
}

fn unique_pixel_document(width: u32, height: u32) -> DocumentState {
    let mut doc = dummy_document(width, height);
    let mut rgba = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            rgba.put_pixel(
                x,
                y,
                Rgba([x as u8, y as u8, ((x * 7 + y * 13) % 251) as u8, 255]),
            );
        }
    }
    doc.decoded.rgba = Arc::new(rgba);
    doc
}

fn apply_imageops_sequence(base: &RgbaImage, ops: &[SpatialTransformOp]) -> RgbaImage {
    ops.iter().fold(base.clone(), |img, &op| match op {
        SpatialTransformOp::RotateCw => imageops::rotate90(&img),
        SpatialTransformOp::RotateCcw => imageops::rotate270(&img),
        SpatialTransformOp::FlipHorizontal => imageops::flip_horizontal(&img),
        SpatialTransformOp::FlipVertical => imageops::flip_vertical(&img),
    })
}

fn verify_spatial_sequence_alignment_and_undo(ops: &[SpatialTransformOp], expect_identity: bool) {
    let mut doc = unique_pixel_document(16, 10);
    let target_px = (3_u32, 2_u32);
    let expected_pixel = *doc.decoded.rgba.get_pixel(target_px.0, target_px.1);
    let marker_rect = rect_item(
        1,
        Rect2::new(3.0, 2.0, 1.0, 1.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let marker_number = AnnotationItem {
        id: AnnotationId(2),
        kind: AnnotationKind::Number {
            center: Point2::new(3.5, 2.5),
            number: 1,
            radius: 6.0,
            color: RgbaColor::BLUE,
        },
    };
    doc.annotations = vec![marker_rect, marker_number];
    doc.next_annotation_id = 3;
    doc.mark_clean();

    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();

    let mut snapshots = vec![(doc.transform, doc.annotations.clone())];
    for &op in ops {
        fsm.apply_spatial_transform(op, &mut doc, &mut history);
        snapshots.push((doc.transform, doc.annotations.clone()));
    }

    let rendered =
        apply_transform(&doc.decoded.rgba, &doc.transform.spec).expect("apply document transform");
    let reference = apply_imageops_sequence(&doc.decoded.rgba, ops);
    assert_eq!(rendered, reference, "pixels diverged for {ops:?}");

    let rect_bounds = doc.annotations[0].visual_bounds();
    assert_eq!(rect_bounds.width, 1.0);
    assert_eq!(rect_bounds.height, 1.0);
    let rx = rect_bounds.x as u32;
    let ry = rect_bounds.y as u32;
    assert_eq!(
        *rendered.get_pixel(rx, ry),
        expected_pixel,
        "rect annotation drifted from pixel for {ops:?}"
    );

    let AnnotationKind::Number { center, .. } = doc.annotations[1].kind else {
        panic!("expected number annotation");
    };
    assert_eq!((center.x.floor() as u32, center.y.floor() as u32), (rx, ry));

    if expect_identity {
        assert!(doc.transform.is_identity(), "expected identity for {ops:?}");
        assert!(!doc.is_dirty(), "expected clean document for {ops:?}");
    }

    let final_state = (doc.transform, doc.annotations.clone());
    for expected in snapshots.iter().rev().skip(1) {
        assert!(history.undo(&mut doc));
        assert_eq!(doc.transform, expected.0);
        assert_eq!(doc.annotations, expected.1);
    }
    assert!(!history.undo(&mut doc));
    assert!(doc.transform.is_identity());
    assert!(!doc.is_dirty());

    for expected in snapshots.iter().skip(1) {
        assert!(history.redo(&mut doc));
        assert_eq!(doc.transform, expected.0);
        assert_eq!(doc.annotations, expected.1);
    }
    assert_eq!((doc.transform, doc.annotations), final_state);
}

#[test]
fn spatial_transforms_keep_pixels_and_annotations_aligned_with_exact_undo() {
    use SpatialTransformOp::{FlipHorizontal, FlipVertical, RotateCcw, RotateCw};

    verify_spatial_sequence_alignment_and_undo(&[FlipHorizontal, RotateCw], false);
    verify_spatial_sequence_alignment_and_undo(&[FlipVertical, RotateCw], false);
    verify_spatial_sequence_alignment_and_undo(&[FlipHorizontal, RotateCcw], false);
    verify_spatial_sequence_alignment_and_undo(&[FlipVertical, RotateCcw], false);
    verify_spatial_sequence_alignment_and_undo(
        &[RotateCw, FlipHorizontal, RotateCw, FlipVertical],
        false,
    );
    verify_spatial_sequence_alignment_and_undo(
        &[FlipHorizontal, FlipVertical, RotateCw, RotateCw],
        true,
    );
    verify_spatial_sequence_alignment_and_undo(
        &[FlipHorizontal, RotateCw, RotateCw, FlipVertical],
        true,
    );
}

#[test]
fn highlighter_spotlight_shape_styles_and_custom_numbering_work_end_to_end() {
    let mut doc = dummy_document(320, 240);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();
    let none = PointerModifiers::default();

    // Highlighter freehand draw uses highlighter width independently of stroke width.
    fsm.set_tool(ToolMode::Highlighter, &mut history);
    fsm.apply_color(RgbaColor::AMBER, Some(&mut doc), &mut history);
    fsm.apply_highlighter_width(30.0, Some(&mut doc), &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(20.0, 30.0),
            img_pt: Point2::new(20.0, 30.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    fsm.on_pointer_move(
        &doc,
        Point2::new(140.0, 30.0),
        Point2::new(140.0, 30.0),
        none,
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations[0].highlighter_width(), Some(30.0));
    assert_eq!(fsm.settings.stroke_width, 3.0);

    // Spotlight creates a cutout region and supports shape/radius/opacity updates.
    fsm.set_tool(ToolMode::Spotlight, &mut history);
    fsm.apply_spotlight_shape(SpotlightShape::Rect, Some(&mut doc), &mut history);
    fsm.apply_corner_radius(12.0, Some(&mut doc), &mut history);
    fsm.apply_spotlight_opacity(192, Some(&mut doc), &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(40.0, 60.0),
            img_pt: Point2::new(40.0, 60.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    fsm.on_pointer_move(
        &doc,
        Point2::new(180.0, 150.0),
        Point2::new(180.0, 150.0),
        none,
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(
        doc.annotations[1].spotlight_shape(),
        Some(SpotlightShape::Rect)
    );
    assert_eq!(doc.annotations[1].corner_radius(), Some(12.0));
    assert_eq!(doc.annotations[1].spotlight_opacity(), Some(192));

    // Number custom start counter advances only on commit and resets cleanly to max + 1.
    fsm.set_tool(ToolMode::Number, &mut history);
    assert!(fsm.set_next_number(Some(5)));
    assert_eq!(fsm.effective_next_number(&doc), 5);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(60.0, 60.0),
            img_pt: Point2::new(60.0, 60.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    // Transient preview does not advance the override before commit.
    let _ = fsm.transient_annotations(&doc);
    assert_eq!(fsm.next_number_override, Some(5));
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations[2].marker_number(), Some(5));
    assert_eq!(fsm.next_number_override, Some(6));

    // Resetting override falls back to max + 1 (6), and restarting at 1 works.
    assert!(fsm.set_next_number(None));
    assert_eq!(fsm.effective_next_number(&doc), 6);
    assert!(fsm.set_next_number(Some(1)));
    assert_eq!(fsm.effective_next_number(&doc), 1);

    // Selecting the number badge lets the user renumber it directly.
    fsm.set_tool(ToolMode::Pointer, &mut history);
    fsm.selection.set_single(doc.annotations[2].id);
    fsm.apply_marker_number(9, Some(&mut doc), &mut history);
    assert_eq!(doc.annotations[2].marker_number(), Some(9));
}

#[test]
fn multiple_spotlights_group_automatically_and_sync_scrim_opacity() {
    let mut doc = dummy_document(320, 240);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();
    let none = PointerModifiers::default();

    // Draw Spotlight #1, then an Arrow on top, then Spotlight #2.
    fsm.set_tool(ToolMode::Spotlight, &mut history);
    fsm.apply_spotlight_opacity(140, Some(&mut doc), &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(20.0, 20.0),
            img_pt: Point2::new(20.0, 20.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    fsm.on_pointer_move(
        &doc,
        Point2::new(100.0, 90.0),
        Point2::new(100.0, 90.0),
        none,
    );
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );

    fsm.set_tool(ToolMode::Arrow, &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(10.0, 10.0),
            img_pt: Point2::new(10.0, 10.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    fsm.on_pointer_move(&doc, Point2::new(60.0, 60.0), Point2::new(60.0, 60.0), none);
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );

    // Drawing Spotlight #2 inserts right next to Spotlight #1 (index 1, underneath Arrow),
    // and live transient preview steps `first_changed_idx` back to index 0 so both unify live.
    fsm.set_tool(ToolMode::Spotlight, &mut history);
    fsm.on_pointer_down(
        &doc,
        &mut history,
        PointerDownInput {
            vp_pt: Point2::new(160.0, 80.0),
            img_pt: Point2::new(160.0, 80.0),
            scale: 1.0,
            modifiers: none,
            click_count: 1,
        },
    );
    assert_eq!(
        fsm.on_pointer_move(
            &doc,
            Point2::new(260.0, 180.0),
            Point2::new(260.0, 180.0),
            none,
        ),
        PointerMoveOutcome::NeedsTransientPreview {
            first_changed_idx: 0
        }
    );
    let (preview_idx, preview_items) = fsm
        .transient_annotations(&doc)
        .expect("spotlight #2 preview");
    assert_eq!(preview_idx, 0);
    assert!(matches!(
        preview_items[0].kind,
        AnnotationKind::Spotlight { .. }
    ));
    assert!(matches!(
        preview_items[1].kind,
        AnnotationKind::Spotlight { .. }
    ));
    assert!(matches!(
        preview_items[2].kind,
        AnnotationKind::Arrow { .. }
    ));
    assert_eq!(
        fsm.on_pointer_up(&mut doc, &mut history, 1.0),
        FinishOutcome::Committed
    );
    assert!(matches!(
        doc.annotations[0].kind,
        AnnotationKind::Spotlight { .. }
    ));
    assert!(matches!(
        doc.annotations[1].kind,
        AnnotationKind::Spotlight { .. }
    ));
    assert!(matches!(
        doc.annotations[2].kind,
        AnnotationKind::Arrow { .. }
    ));

    // Selecting only Spotlight #2 and changing dim opacity updates both spotlights together.
    fsm.set_tool(ToolMode::Pointer, &mut history);
    fsm.selection.set_single(doc.annotations[1].id);
    fsm.apply_spotlight_opacity(96, Some(&mut doc), &mut history);
    assert_eq!(doc.annotations[0].spotlight_opacity(), Some(96));
    assert_eq!(doc.annotations[1].spotlight_opacity(), Some(96));

    // Undo restores opacity, then removes Spotlight #2 cleanly.
    assert!(history.undo(&mut doc));
    assert_eq!(doc.annotations[0].spotlight_opacity(), Some(140));
    assert_eq!(doc.annotations[1].spotlight_opacity(), Some(140));
    assert!(history.undo(&mut doc));
    assert_eq!(doc.annotations.len(), 2);
    assert!(matches!(
        doc.annotations[1].kind,
        AnnotationKind::Arrow { .. }
    ));
}

#[test]
fn coalesced_multiselection_color_and_mixed_spotlight_opacity_undo_cleanly() {
    // 1. Multi-selected [R1(RED), R2(BLUE)] -> RED -> GREEN within 600ms -> Undo restores BOTH.
    let mut doc = dummy_document(200, 200);
    let r1 = rect_item(
        1,
        Rect2::new(10.0, 10.0, 30.0, 30.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    );
    let r2 = rect_item(
        2,
        Rect2::new(60.0, 10.0, 30.0, 30.0),
        RgbaColor::BLUE,
        ShapeFillMode::Outline,
    );
    doc.annotations = vec![r1, r2];
    doc.next_annotation_id = 3;
    doc.mark_clean();

    let mut history = EditHistory::default();
    let mut fsm = ToolFsm {
        tool: ToolMode::Pointer,
        selection: SelectionSet::from_ids([AnnotationId(1), AnnotationId(2)]),
        ..Default::default()
    };

    // First click RED changes only R2; second click GREEN within coalesce window changes both.
    fsm.apply_color(RgbaColor::RED, Some(&mut doc), &mut history);
    fsm.apply_color(RgbaColor::GREEN, Some(&mut doc), &mut history);
    assert_eq!(doc.annotations[0].color(), Some(RgbaColor::GREEN));
    assert_eq!(doc.annotations[1].color(), Some(RgbaColor::GREEN));
    assert!(doc.is_dirty());

    assert!(history.undo(&mut doc));
    assert!(!history.can_undo());
    assert_eq!(doc.annotations[0].color(), Some(RgbaColor::RED));
    assert_eq!(doc.annotations[1].color(), Some(RgbaColor::BLUE));
    assert!(!doc.is_dirty());

    assert!(history.redo(&mut doc));
    assert_eq!(doc.annotations[0].color(), Some(RgbaColor::GREEN));
    assert_eq!(doc.annotations[1].color(), Some(RgbaColor::GREEN));

    // 2. Mixed-opacity contiguous spotlights [S1(140), S2(192)] -> 140 -> 96 -> Undo restores BOTH.
    let mut sp_doc = dummy_document(200, 200);
    sp_doc.annotations = vec![
        AnnotationItem {
            id: AnnotationId(1),
            kind: AnnotationKind::Spotlight {
                region: Rect2::new(10.0, 10.0, 40.0, 40.0),
                shape: SpotlightShape::Rect,
                corner_radius: 0.0,
                dim_opacity: 140,
            },
        },
        AnnotationItem {
            id: AnnotationId(2),
            kind: AnnotationKind::Spotlight {
                region: Rect2::new(80.0, 10.0, 40.0, 40.0),
                shape: SpotlightShape::Rect,
                corner_radius: 0.0,
                dim_opacity: 192,
            },
        },
    ];
    sp_doc.next_annotation_id = 3;
    sp_doc.mark_clean();

    let mut sp_history = EditHistory::default();
    let mut sp_fsm = ToolFsm {
        tool: ToolMode::Pointer,
        selection: SelectionSet::single(AnnotationId(1)),
        ..Default::default()
    };
    let initial_default_opacity = sp_fsm.settings.spotlight_opacity;

    sp_fsm.apply_spotlight_opacity(140, Some(&mut sp_doc), &mut sp_history);
    sp_fsm.apply_spotlight_opacity(96, Some(&mut sp_doc), &mut sp_history);
    assert_eq!(sp_doc.annotations[0].spotlight_opacity(), Some(96));
    assert_eq!(sp_doc.annotations[1].spotlight_opacity(), Some(96));
    // Editing existing objects must never overwrite tool default spotlight opacity.
    assert_eq!(sp_fsm.settings.spotlight_opacity, initial_default_opacity);

    assert!(sp_history.undo(&mut sp_doc));
    assert!(!sp_history.can_undo());
    assert_eq!(sp_doc.annotations[0].spotlight_opacity(), Some(140));
    assert_eq!(sp_doc.annotations[1].spotlight_opacity(), Some(192));
    assert!(!sp_doc.is_dirty());

    assert!(sp_history.redo(&mut sp_doc));
    assert_eq!(sp_doc.annotations[0].spotlight_opacity(), Some(96));
    assert_eq!(sp_doc.annotations[1].spotlight_opacity(), Some(96));
}

#[test]
fn apply_resize_enforces_budget_and_roundtrips_with_rotate_crop_and_undo() {
    let mut doc = dummy_document(200, 100);
    doc.annotations.push(rect_item(
        1,
        Rect2::new(20.0, 10.0, 40.0, 20.0),
        RgbaColor::RED,
        ShapeFillMode::Outline,
    ));
    doc.next_annotation_id = 2;
    doc.mark_clean();

    let mut history = EditHistory::default();
    let mut fsm = ToolFsm::default();

    // Reject zero, >32768 edge, and >1 GiB RGBA8 dimensions without mutating doc or history.
    assert!(!fsm.apply_resize(0, 100, &mut doc, &mut history));
    assert!(!fsm.apply_resize(32_769, 100, &mut doc, &mut history));
    assert!(!fsm.apply_resize(20_000, 20_000, &mut doc, &mut history));
    assert!(!history.can_undo());
    assert_eq!(doc.output_dimensions(), (200, 100));

    // Valid resize -> rotate -> staged crop cleared on transform -> crop -> full undo stack.
    assert!(fsm.set_staged_crop(PixelRect::new(10, 10, 80, 60), 200, 100));
    assert!(fsm.apply_resize(400, 200, &mut doc, &mut history));
    assert!(fsm.staged_crop.is_none());
    assert_eq!(doc.output_dimensions(), (400, 200));
    assert_eq!(
        doc.annotations[0].visual_bounds(),
        Rect2::new(40.0, 20.0, 80.0, 40.0)
    );

    assert!(fsm.set_staged_crop(PixelRect::new(20, 20, 200, 100), 400, 200));
    fsm.apply_spatial_transform(SpatialTransformOp::RotateCw, &mut doc, &mut history);
    assert!(fsm.staged_crop.is_none());
    assert_eq!(doc.output_dimensions(), (200, 400));

    assert!(fsm.set_staged_crop(PixelRect::new(20, 20, 160, 200), 200, 400));
    assert!(fsm.apply_staged_crop(&mut doc, &mut history));
    assert_eq!(doc.output_dimensions(), (160, 200));

    assert!(history.undo(&mut doc));
    assert_eq!(doc.output_dimensions(), (200, 400));
    assert!(history.undo(&mut doc));
    assert_eq!(doc.output_dimensions(), (400, 200));
    assert!(history.undo(&mut doc));
    assert_eq!(doc.output_dimensions(), (200, 100));
    assert_eq!(
        doc.annotations[0].visual_bounds(),
        Rect2::new(20.0, 10.0, 40.0, 20.0)
    );
    assert!(!doc.is_dirty());
}

#[test]
fn set_crop_aspect_never_shrinks_on_repeated_toggles_and_crop_drag_clamps_preserving_ratio() {
    let mut fsm = ToolFsm::default();
    assert!(fsm.set_crop_aspect(CropAspect::Ratio16x9, 1000, 800));
    let first_16x9 = fsm.staged_crop.expect("16:9 crop staged");
    assert_eq!(first_16x9.width, 1000);
    assert_eq!(first_16x9.height, 563);

    assert!(fsm.set_crop_aspect(CropAspect::Ratio4x3, 1000, 800));
    assert_eq!(fsm.staged_crop, Some(PixelRect::new(0, 25, 1000, 750)));

    assert!(fsm.set_crop_aspect(CropAspect::Square, 1000, 800));
    assert_eq!(fsm.staged_crop, Some(PixelRect::new(100, 0, 800, 800)));

    // Toggling back to 16:9 restores the exact full centered 16:9 box without shrinking.
    assert!(fsm.set_crop_aspect(CropAspect::Ratio16x9, 1000, 800));
    assert_eq!(fsm.staged_crop, Some(first_16x9));

    // Dragging an aspect-locked crop past the right canvas edge stays within bounds and preserves 16:9.
    let clamped = crop_drag_rect(
        Point2::new(150.0, 10.0),
        Point2::new(260.0, 90.0),
        false,
        CropAspect::Ratio16x9,
        200,
        100,
    );
    assert!((clamped.x - 150.0).abs() < 1e-3);
    assert!((clamped.y - 10.0).abs() < 1e-3);
    assert!(clamped.right() <= 200.0 + 1e-3);
    assert!(clamped.bottom() <= 100.0 + 1e-3);
    assert!((clamped.width / clamped.height - (16.0 / 9.0)).abs() < 1e-3);

    // Dragging top-left past (0, 0) with Shift (1:1) stays inside canvas and remains square.
    let clamped_sq = crop_drag_rect(
        Point2::new(40.0, 60.0),
        Point2::new(-30.0, -20.0),
        true,
        CropAspect::Free,
        200,
        100,
    );
    assert!(clamped_sq.x >= 0.0);
    assert!(clamped_sq.y >= 0.0);
    assert!((clamped_sq.width - 40.0).abs() < 1e-3);
    assert!((clamped_sq.height - 40.0).abs() < 1e-3);
}

#[test]
fn rounded_rect_hit_test_and_degenerate_stroke_resize_behave_cleanly() {
    let rounded = AnnotationItem {
        id: AnnotationId(1),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(0.0, 0.0, 100.0, 80.0),
            stroke: RgbaColor::RED,
            stroke_width: 3.0,
            fill_mode: ShapeFillMode::Outline,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 24.0,
        },
    };
    // Point directly on the 45-degree rounded arc: 24 * (1 - 1/sqrt(2)) ≈ 7.03.
    let arc_offset = 24.0 * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    assert_eq!(
        hit_test_canvas(
            std::slice::from_ref(&rounded),
            &SelectionSet::empty(),
            Point2::new(arc_offset, arc_offset),
            ToolMode::Pointer,
            4.0,
        ),
        Some(HitTarget::Body {
            id: AnnotationId(1)
        })
    );
    // Sharp outer corner (0, 0) is ~9.94px outside the rounded arc and misses at 4x zoom.
    assert_eq!(
        hit_test_canvas(
            std::slice::from_ref(&rounded),
            &SelectionSet::empty(),
            Point2::new(0.0, 0.0),
            ToolMode::Pointer,
            4.0,
        ),
        None
    );

    // Solid rect has zero stroke half-width, so a click outside by 4px at 4x zoom (pad=1.5) misses
    // even if stored `stroke_width` is large (24px).
    let solid = AnnotationItem {
        id: AnnotationId(2),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(20.0, 20.0, 40.0, 40.0),
            stroke: RgbaColor::BLUE,
            stroke_width: 24.0,
            fill_mode: ShapeFillMode::Solid,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    };
    assert_eq!(
        hit_test_canvas(
            std::slice::from_ref(&solid),
            &SelectionSet::empty(),
            Point2::new(16.0, 40.0),
            ToolMode::Pointer,
            4.0,
        ),
        None
    );

    // Horizontal 1D brush stroke resizes X cleanly without drifting Y to midpoint or blowing up on Ctrl.
    let horiz = AnnotationItem {
        id: AnnotationId(3),
        kind: AnnotationKind::Brush {
            points: vec![Point2::new(20.0, 50.0), Point2::new(80.0, 50.0)],
            color: RgbaColor::GREEN,
            stroke_width: 4.0,
        },
    };
    let resized_horiz = resize_item_with_handle(
        &horiz,
        HandleKind::Se,
        Point2::new(140.0, 90.0),
        ResizeModifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    let AnnotationKind::Brush { points, .. } = resized_horiz.kind else {
        panic!("expected brush");
    };
    assert_eq!(
        points,
        vec![Point2::new(20.0, 50.0), Point2::new(140.0, 50.0)]
    );

    // Single-point brush dot stays anchored on handle drag instead of jumping to midpoint.
    let dot = AnnotationItem {
        id: AnnotationId(4),
        kind: AnnotationKind::Brush {
            points: vec![Point2::new(50.0, 50.0)],
            color: RgbaColor::GREEN,
            stroke_width: 4.0,
        },
    };
    assert_eq!(
        resize_item_with_handle(
            &dot,
            HandleKind::Se,
            Point2::new(100.0, 100.0),
            ResizeModifiers {
                ctrl: true,
                ..Default::default()
            },
        ),
        dot
    );
}

#[test]
fn new_text_click_aligns_first_line_center_with_cursor_and_tracks_font_size() {
    use super::tool_fsm::{PointerDownOutcome, StyleApplyOutcome};
    let mut doc = dummy_document(300, 300);
    let mut history = EditHistory::default();
    let mut fsm = ToolFsm {
        tool: ToolMode::Text,
        ..Default::default()
    };
    fsm.settings.font_size = 32.0;

    let click = Point2::new(80.0, 120.0);
    assert_eq!(
        fsm.on_pointer_down(
            &doc,
            &mut history,
            PointerDownInput {
                vp_pt: click,
                img_pt: click,
                scale: 1.0,
                modifiers: PointerModifiers::default(),
                click_count: 1,
            },
        ),
        PointerDownOutcome::OpenTextEditor {
            initial_text: String::new(),
        }
    );

    // Resizing font_size while editing a new text draft keeps the first line centered on the click.
    assert_eq!(
        fsm.apply_font_size(48.0, Some(&mut doc), &mut history),
        StyleApplyOutcome::UpdatedTextDraft
    );
    assert_eq!(
        fsm.commit_text_draft("测试Hello", &mut doc, &mut history),
        FinishOutcome::Committed
    );
    assert_eq!(doc.annotations.len(), 1);
    let AnnotationKind::Text {
        position,
        font_size,
        ..
    } = &doc.annotations[0].kind
    else {
        panic!("expected text annotation");
    };
    assert!((position.x - click.x).abs() < 1e-3);
    assert!((font_size - 48.0).abs() < 1e-3);

    let bounds = doc.annotations[0].visual_bounds();
    let center_y = bounds.y + bounds.height * 0.5;
    assert!(
        bounds.y < click.y && bounds.y + bounds.height > click.y,
        "rendered text bounds {bounds:?} should straddle click y={} rather than sitting wholly below it",
        click.y
    );
    assert!(
        (center_y - click.y).abs() < font_size * 0.25,
        "text vertical center {center_y} should stay close to click y={} (bounds={bounds:?})",
        click.y
    );
}
