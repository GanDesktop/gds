use std::{fs, path::Path, sync::Arc};

use gds::service::{
    file_tags,
    image::{
        decode::DecodedImage,
        encode::{EncodeOptions, encode_rgba},
        io::SaveMode,
        metadata::{
            EditableFields, ExifSummary, GpsCoords, MetadataBundle, SanitizePolicy, TechnicalFacts,
            inspect_bytes,
        },
        ops::StrokeStyle,
        source::{FileStamp, Format, MemoryOrigin, Origin},
    },
};
use image::{Rgba, RgbaImage};

use crate::{
    entities::{
        document::{
            AnnotationId, AnnotationItem, AnnotationKind, CompleteComposite, DocumentState,
            RgbaColor, ShapeFillMode,
        },
        metadata::MetadataState,
        preferences::Preferences,
    },
    shared::geometry::Rect2,
};

use super::{
    PixelSource, SavePlan, build_clipboard_plan, build_save_plan, execute_clipboard_blocking,
    execute_save_blocking,
};

fn doc_with_red_square(width: u32, height: u32) -> DocumentState {
    let rgba = RgbaImage::from_pixel(width, height, Rgba([220, 20, 20, 255]));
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
                frame_count: None,
            },
            exif: ExifSummary::default(),
            editable: EditableFields::default(),
            raw_exif: None,
            raw_icc: None,
        },
        is_preview_downscaled: false,
        source_bytes: Arc::from([]),
    };
    DocumentState::from_decoded(decoded)
}

#[test]
fn stale_render_cache_still_bakes_annotations_into_save_and_clipboard_exports() {
    let mut doc = doc_with_red_square(16, 16);
    // Simulate a stale cached complete buffer at revision 0.
    doc.cache.complete = Some(CompleteComposite {
        revision: 0,
        rgba: Arc::clone(&doc.decoded.rgba),
    });

    // Now apply a bright blue rectangle annotation without waiting for RenderCache update.
    doc.annotations.push(AnnotationItem {
        id: AnnotationId(1),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(0.0, 0.0, 16.0, 16.0),
            stroke: RgbaColor::BLUE,
            stroke_width: 4.0,
            fill_mode: ShapeFillMode::Solid,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    });
    doc.bump_revision();
    assert_eq!(doc.edit_revision, 1);

    let meta = MetadataState::from_bundle(doc.decoded.metadata.clone(), Vec::new());
    let prefs = Preferences::default();

    let clip_plan = build_clipboard_plan(&doc, Some(&meta), &prefs);
    assert!(matches!(
        clip_plan.pixels,
        PixelSource::NeedsComposite { .. }
    ));
    let png_bytes = execute_clipboard_blocking(clip_plan).expect("clipboard PNG encode");
    let decoded_clip = image::load_from_memory(&png_bytes)
        .expect("decode clipboard PNG")
        .to_rgba8();
    assert_eq!(*decoded_clip.get_pixel(8, 8), Rgba([59, 130, 246, 255]));

    let dir = tempfile::tempdir().expect("tempdir");
    let out_path = dir.path().join("redacted.png");
    let save_plan = build_save_plan(out_path.clone(), SaveMode::SaveAs, &doc, &meta, &prefs);
    assert!(matches!(
        save_plan,
        SavePlan::PixelEncodeSave {
            pixels: PixelSource::NeedsComposite { .. },
            ..
        }
    ));
    let outcome = execute_save_blocking(save_plan).expect("save PNG");
    let decoded_saved = image::open(&out_path).expect("reopen saved PNG").to_rgba8();
    assert_eq!(*decoded_saved.get_pixel(8, 8), Rgba([59, 130, 246, 255]));
    assert!(outcome.composited_rgba.is_some());
    assert!(outcome.saved_tags.is_empty());
}

#[test]
fn pixel_source_reads_complete_at_revision_and_never_uses_transient_or_stale_cache() {
    let mut doc = doc_with_red_square(16, 16);
    doc.annotations.push(AnnotationItem {
        id: AnnotationId(1),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(2.0, 2.0, 12.0, 12.0),
            stroke: RgbaColor::GREEN,
            stroke_width: 2.0,
            fill_mode: ShapeFillMode::Solid,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    });
    doc.bump_revision();
    let complete_buf = Arc::new(RgbaImage::from_pixel(16, 16, Rgba([34, 197, 94, 255])));
    doc.cache.complete = Some(CompleteComposite {
        revision: doc.edit_revision,
        rgba: Arc::clone(&complete_buf),
    });

    match PixelSource::from_document(&doc) {
        PixelSource::Ready(rgba) => assert!(Arc::ptr_eq(&rgba, &complete_buf)),
        PixelSource::NeedsComposite { .. } => panic!("expected matching complete buffer reuse"),
    }

    // After another committed edit before `complete` catches up, `from_document` falls back to
    // independent compositing rather than returning the stale `complete` buffer.
    doc.annotations.clear();
    doc.bump_revision();
    let meta = MetadataState::from_bundle(doc.decoded.metadata.clone(), Vec::new());
    let plan = build_clipboard_plan(&doc, Some(&meta), &Preferences::default());
    assert!(matches!(plan.pixels, PixelSource::Ready(_)));
    let bytes = execute_clipboard_blocking(plan).expect("clipboard PNG encode");
    let decoded = image::load_from_memory(&bytes)
        .expect("decode PNG")
        .to_rgba8();
    assert_eq!(*decoded.get_pixel(8, 8), Rgba([220, 20, 20, 255]));
}

fn local_png_doc(path: &Path, tags: Vec<String>) -> (DocumentState, MetadataState) {
    let rgba = RgbaImage::from_pixel(8, 8, Rgba([20, 180, 90, 255]));
    let source_bytes = encode_rgba(
        &rgba,
        &EncodeOptions {
            format: Format::Png,
            jpeg_quality: 92,
            png_fast: true,
            existing_exif: None,
            metadata_edits: None,
            sanitize_policy: SanitizePolicy::KeepSafeOnPixelExport,
            jpeg_matte: [255, 255, 255],
        },
    )
    .expect("encode PNG");
    fs::write(path, &source_bytes).expect("write PNG");
    let stamp = FileStamp::capture(path).expect("stamp");
    let bundle = MetadataBundle {
        technical: TechnicalFacts {
            format: Format::Png,
            width: 8,
            height: 8,
            file_bytes: Some(source_bytes.len() as u64),
            color_type: "Rgba8".to_owned(),
            has_alpha: true,
            orientation: 1,
            icc_profile_name: None,
            has_icc_profile: false,
            frame_count: None,
        },
        exif: ExifSummary::default(),
        editable: EditableFields::default(),
        raw_exif: None,
        raw_icc: None,
    };
    let decoded = DecodedImage {
        origin: Origin::LocalFile {
            path: path.to_path_buf(),
            stamp: Some(stamp),
        },
        format: Format::Png,
        rgba: Arc::new(rgba),
        metadata: bundle.clone(),
        is_preview_downscaled: false,
        source_bytes: Arc::from(source_bytes),
    };
    (
        DocumentState::from_decoded(decoded),
        MetadataState::from_bundle(bundle, tags),
    )
}

#[test]
fn overwrite_and_save_as_preserve_and_sync_user_xdg_tags() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src_path = dir.path().join("source.png");
    let initial_tags = vec!["keep".to_owned(), "old".to_owned()];
    let (mut doc, mut meta) = local_png_doc(&src_path, initial_tags.clone());
    let xattr_supported = file_tags::write(&src_path, &initial_tags).is_ok();
    if !xattr_supported {
        // On non-xattr temp filesystems, unchanged overwrite must still succeed cleanly.
        let plan = build_save_plan(
            src_path.clone(),
            SaveMode::Overwrite { expected: None },
            &doc,
            &meta,
            &Preferences::default(),
        );
        let outcome = execute_save_blocking(plan).expect("save without xattr support");
        assert!(outcome.saved_tags.is_empty());
        return;
    }

    // Overwrite (`Ctrl+S`) preserves unrelated external tags while applying user tag deltas.
    file_tags::write(
        &src_path,
        &["keep".to_owned(), "old".to_owned(), "external".to_owned()],
    )
    .expect("add external tag");
    meta.tags = vec!["keep".to_owned(), "new".to_owned()];
    meta.tags_dirty = true;
    let overwrite_plan = build_save_plan(
        src_path.clone(),
        SaveMode::Overwrite { expected: None },
        &doc,
        &meta,
        &Preferences::default(),
    );
    let overwrite_outcome = execute_save_blocking(overwrite_plan).expect("overwrite PNG");
    let expected_src_tags = vec!["keep".to_owned(), "external".to_owned(), "new".to_owned()];
    assert_eq!(overwrite_outcome.saved_tags, expected_src_tags);
    assert_eq!(
        file_tags::read(&src_path).expect("read overwritten tags"),
        expected_src_tags
    );

    // `Save As` with dirty tags writes `edited_tags` (retaining kept tags even if in `original_tags`).
    if let Origin::LocalFile { stamp, .. } = &mut doc.decoded.origin {
        *stamp = Some(overwrite_outcome.stamp);
    }
    let save_as_dirty = dir.path().join("save_as_dirty.png");
    let dirty_plan = build_save_plan(
        save_as_dirty.clone(),
        SaveMode::SaveAs,
        &doc,
        &meta,
        &Preferences::default(),
    );
    let dirty_outcome = execute_save_blocking(dirty_plan).expect("save as dirty tags");
    assert_eq!(dirty_outcome.saved_tags, vec!["keep", "new"]);
    assert_eq!(
        file_tags::read(&save_as_dirty).expect("read save_as_dirty tags"),
        vec!["keep", "new"]
    );

    // `Save As` with untouched non-empty tags copies them onto the destination file.
    meta.original_tags = meta.tags.clone();
    meta.tags_dirty = false;
    let save_as_copy = dir.path().join("save_as_copy.png");
    let copy_plan = build_save_plan(
        save_as_copy.clone(),
        SaveMode::SaveAs,
        &doc,
        &meta,
        &Preferences::default(),
    );
    let copy_outcome = execute_save_blocking(copy_plan).expect("save as untouched tags");
    assert_eq!(copy_outcome.saved_tags, vec!["keep", "new"]);
    assert_eq!(
        file_tags::read(&save_as_copy).expect("read save_as_copy tags"),
        vec!["keep", "new"]
    );
}

#[test]
fn staged_privacy_clear_and_draft_edits_commit_losslessly_on_save() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("private.png");
    let rgba = RgbaImage::from_pixel(8, 8, Rgba([40, 120, 200, 255]));
    let initial_edits = EditableFields {
        title: Some("Harbor".to_owned()),
        artist: Some("Alice".to_owned()),
        copyright: Some("Copyright Alice".to_owned()),
        gps: Some(GpsCoords {
            latitude: 35.6762,
            longitude: 139.6503,
        }),
        ..EditableFields::default()
    };
    let initial_bytes = encode_rgba(
        &rgba,
        &EncodeOptions {
            format: Format::Png,
            jpeg_quality: 92,
            png_fast: true,
            existing_exif: None,
            metadata_edits: Some(&initial_edits),
            sanitize_policy: SanitizePolicy::PreserveWithEdits,
            jpeg_matte: [255, 255, 255],
        },
    )
    .expect("encode PNG with privacy metadata");
    fs::write(&path, &initial_bytes).expect("write PNG");
    let stamp = FileStamp::capture(&path).expect("stamp");
    let bundle = inspect_bytes(
        &initial_bytes,
        Format::Png,
        Some(initial_bytes.len() as u64),
    )
    .expect("inspect initial PNG");
    assert_eq!(bundle.editable.artist.as_deref(), Some("Alice"));
    assert_eq!(
        bundle.editable.copyright.as_deref(),
        Some("Copyright Alice")
    );
    assert!(bundle.editable.gps.is_some());

    let decoded = DecodedImage {
        origin: Origin::LocalFile {
            path: path.clone(),
            stamp: Some(stamp),
        },
        format: Format::Png,
        rgba: Arc::new(rgba),
        metadata: bundle.clone(),
        is_preview_downscaled: false,
        source_bytes: Arc::from(initial_bytes.as_slice()),
    };
    let doc = DocumentState::from_decoded(decoded);
    let mut meta = MetadataState::from_bundle(bundle, Vec::new());

    // Staging Clear Metadata dirties draft state without touching the file on disk.
    meta.clear_privacy();
    meta.draft.title = Some("Harbor Cleaned".to_owned());
    assert!(meta.is_dirty());
    assert_eq!(
        fs::read(&path).expect("disk unchanged before save"),
        initial_bytes
    );

    let plan = build_save_plan(
        path,
        SaveMode::Overwrite { expected: None },
        &doc,
        &meta,
        &Preferences::default(),
    );
    assert!(matches!(
        plan,
        SavePlan::LosslessMetadataRewrite {
            policy: SanitizePolicy::StripPrivacy,
            ..
        }
    ));

    let outcome = execute_save_blocking(plan).expect("lossless metadata save");
    assert!(outcome.composited_rgba.is_none());
    let saved_bundle = inspect_bytes(
        &outcome.source_bytes,
        Format::Png,
        Some(outcome.source_bytes.len() as u64),
    )
    .expect("inspect saved PNG");
    assert_eq!(
        saved_bundle.editable.title.as_deref(),
        Some("Harbor Cleaned")
    );
    assert!(saved_bundle.editable.artist.is_none());
    assert!(saved_bundle.editable.copyright.is_none());
    assert!(saved_bundle.editable.gps.is_none());

    // Save As onto a new file also honors staged privacy clearing during pixel encoding.
    let copy_path = dir.path().join("export_clean.png");
    let copy_plan = build_save_plan(
        copy_path,
        SaveMode::SaveAs,
        &doc,
        &meta,
        &Preferences::default(),
    );
    assert!(matches!(
        copy_plan,
        SavePlan::PixelEncodeSave {
            policy: SanitizePolicy::StripPrivacy,
            ..
        }
    ));
    let copy_outcome = execute_save_blocking(copy_plan).expect("pixel encode save as");
    assert!(copy_outcome.composited_rgba.is_some());
    let copy_bundle = inspect_bytes(
        &copy_outcome.source_bytes,
        Format::Png,
        Some(copy_outcome.source_bytes.len() as u64),
    )
    .expect("inspect copied PNG");
    assert!(copy_bundle.editable.artist.is_none());
    assert!(copy_bundle.editable.copyright.is_none());
    assert!(copy_bundle.editable.gps.is_none());
}

#[test]
fn non_rewritable_format_uses_pixel_encode_save_instead_of_lossless_rewrite() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bmp_path = dir.path().join("sample.bmp");
    let (mut doc, mut meta) = local_png_doc(&dir.path().join("seed.png"), Vec::new());
    doc.decoded.format = Format::Bmp;
    doc.decoded.origin = Origin::LocalFile {
        path: bmp_path.clone(),
        stamp: None,
    };
    meta.clear_privacy();

    let plan = build_save_plan(
        bmp_path,
        SaveMode::Overwrite { expected: None },
        &doc,
        &meta,
        &Preferences::default(),
    );
    assert!(matches!(
        plan,
        SavePlan::PixelEncodeSave {
            format: Format::Bmp,
            policy: SanitizePolicy::StripPrivacy,
            ..
        }
    ));
}

#[test]
fn apply_saved_pixels_clears_preview_downscaled_flag() {
    let mut doc = doc_with_red_square(16, 16);
    doc.decoded.is_preview_downscaled = true;
    let saved = Arc::new(RgbaImage::from_pixel(16, 16, Rgba([10, 20, 30, 255])));
    doc.apply_saved_pixels(saved);
    assert!(!doc.decoded.is_preview_downscaled);
    assert!(!doc.is_dirty());
}

#[test]
fn clipboard_region_plan_crops_subregion_with_annotations_without_mutating_doc() {
    let mut doc = doc_with_red_square(20, 20);
    doc.annotations.push(AnnotationItem {
        id: AnnotationId(1),
        kind: AnnotationKind::Rect {
            rect: Rect2::new(6.0, 4.0, 8.0, 10.0),
            stroke: RgbaColor::GREEN,
            stroke_width: 2.0,
            fill_mode: ShapeFillMode::Solid,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
        },
    });
    doc.bump_revision();
    let meta = MetadataState::from_bundle(doc.decoded.metadata.clone(), Vec::new());
    let prefs = Preferences::default();

    let region = gds::service::image::PixelRect::new(4, 4, 10, 8);
    let plan = super::build_clipboard_region_plan(&doc, region, Some(&meta), &prefs);
    let png = execute_clipboard_blocking(plan).expect("region clipboard encode");
    let cropped = image::load_from_memory(&png)
        .expect("decode cropped clipboard png")
        .to_rgba8();
    assert_eq!(cropped.dimensions(), (10, 8));
    // Left strip (x=0..2 in cropped == x=4..6 in doc) is red base; interior (x=4,y=4 == 8,8) is green rect.
    assert_eq!(*cropped.get_pixel(0, 4), Rgba([220, 20, 20, 255]));
    assert_eq!(*cropped.get_pixel(4, 4), Rgba([34, 197, 94, 255]));
    // Original document dimensions remain untouched.
    assert_eq!(doc.output_dimensions(), (20, 20));
}

#[test]
fn interactive_export_supports_format_quality_resize_and_exif_stripping() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src_path = dir.path().join("photo.png");
    let (doc, meta) = local_png_doc(&src_path, Vec::new());

    assert_eq!(
        super::suggested_export_filename(&doc, Format::Jpeg),
        "photo.jpg"
    );
    assert_eq!(
        super::suggested_export_filename(&doc, Format::WebP),
        "photo.webp"
    );

    // Textured 64x48 canvas so JPEG quality materially affects encoded size.
    let textured = RgbaImage::from_fn(64, 48, |x, y| {
        Rgba([
            ((x * 17 + y * 5) % 256) as u8,
            ((x * 3 + y * 23) % 256) as u8,
            ((x * 11 + y * 13) % 256) as u8,
            255,
        ])
    });
    let exif = doc.decoded.metadata.raw_exif.as_deref();
    let edits = EditableFields {
        description: Some("Caption".to_owned()),
        artist: Some("Alice".to_owned()),
        ..Default::default()
    };

    let high_q = super::encode_export_bytes_blocking(
        &textured,
        &super::ExportOptions {
            format: Format::Jpeg,
            jpeg_quality: 95,
            resize: None,
            strip_exif: false,
        },
        exif,
        Some(&edits),
        false,
    )
    .expect("high-quality JPEG");
    let low_q = super::encode_export_bytes_blocking(
        &textured,
        &super::ExportOptions {
            format: Format::Jpeg,
            jpeg_quality: 25,
            resize: Some((32, 24)),
            strip_exif: true,
        },
        exif,
        Some(&edits),
        false,
    )
    .expect("low-quality resized stripped JPEG");

    assert!(low_q.len() < high_q.len());
    let decoded_low = image::load_from_memory(&low_q)
        .expect("decode resized JPEG")
        .to_rgba8();
    assert_eq!(decoded_low.dimensions(), (32, 24));

    let bundle_high =
        inspect_bytes(&high_q, Format::Jpeg, Some(high_q.len() as u64)).expect("inspect high JPEG");
    assert_eq!(bundle_high.editable.description.as_deref(), Some("Caption"));
    let bundle_low = inspect_bytes(&low_q, Format::Jpeg, Some(low_q.len() as u64))
        .expect("inspect stripped JPEG");
    assert!(bundle_low.raw_exif.is_none());
    assert!(bundle_low.editable.description.is_none());
    assert!(bundle_low.editable.artist.is_none());

    // All 6 exported formats encode cleanly.
    for &fmt in &super::EXPORT_FORMATS {
        let encoded = super::encode_export_bytes_blocking(
            &textured,
            &super::ExportOptions {
                format: fmt,
                jpeg_quality: 85,
                resize: None,
                strip_exif: true,
            },
            None,
            None,
            false,
        )
        .expect("encode supported export format");
        assert!(!encoded.is_empty());
    }
    let _ = meta;
}

#[test]
fn clipboard_and_export_pixel_source_use_active_animation_frame_and_invalidate_cache() {
    use gds::service::image::animation::{Animation, AnimationFrame, AnimationRepeat};
    use std::time::Duration;

    let mut doc = doc_with_red_square(8, 8);
    let red = Arc::new(RgbaImage::from_pixel(8, 8, Rgba([220, 20, 20, 255])));
    let green = Arc::new(RgbaImage::from_pixel(8, 8, Rgba([20, 220, 40, 255])));
    doc.set_animation(Arc::new(Animation {
        frames: vec![
            AnimationFrame {
                rgba: Arc::clone(&red),
                delay: Duration::from_millis(80),
            },
            AnimationFrame {
                rgba: Arc::clone(&green),
                delay: Duration::from_millis(80),
            },
        ],
        repeat: AnimationRepeat::Infinite,
        truncated: false,
    }));
    // Prime a cached composite for frame 0, then step to frame 1.
    doc.cache.complete = Some(CompleteComposite {
        revision: doc.edit_revision,
        rgba: red,
    });
    assert!(doc.set_frame_index(1));
    assert!(
        doc.cache.complete.is_none(),
        "changing active animation frame must invalidate cached composite"
    );

    let meta = MetadataState::from_bundle(doc.decoded.metadata.clone(), Vec::new());
    let prefs = Preferences::default();
    let plan = build_clipboard_plan(&doc, Some(&meta), &prefs);
    let png = execute_clipboard_blocking(plan).expect("clipboard encode of active frame");
    let decoded = image::load_from_memory(&png)
        .expect("decode clipboard png")
        .to_rgba8();
    assert_eq!(*decoded.get_pixel(4, 4), Rgba([20, 220, 40, 255]));
}

fn push_le_ifd_entry(
    out: &mut Vec<u8>,
    tag: u16,
    field_type: u16,
    count: u32,
    value_or_offset: [u8; 4],
) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&field_type.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&value_or_offset);
}

fn sample_exif_with_privacy_tags() -> Vec<u8> {
    // Little-Endian TIFF with IFD0 (Make + ExifIFD) and ExifIFD (MakerNote + BodySerialNumber).
    let mut buf = Vec::new();
    buf.extend_from_slice(b"II*\0");
    buf.extend_from_slice(&8u32.to_le_bytes());

    let make_str = b"Fujifilm\0\0"; // 10 bytes (even)
    let maker_note = b"SECRET-MAKERNOTE"; // 16 bytes (even)
    let serial_str = b"SN-998877\0"; // 10 bytes (even)

    // IFD0 at 8: 2 count + 2*12 entries + 4 next_ifd = 30 bytes -> ends at 38
    let make_offset = 38u32;
    let exif_ifd_offset = make_offset + make_str.len() as u32;
    // ExifIFD: 2 count + 2*12 entries + 4 next_ifd = 30 bytes
    let maker_note_offset = exif_ifd_offset + 30;
    let serial_offset = maker_note_offset + maker_note.len() as u32;

    buf.extend_from_slice(&2u16.to_le_bytes());
    push_le_ifd_entry(&mut buf, 0x010F, 2, 9, make_offset.to_le_bytes());
    push_le_ifd_entry(&mut buf, 0x8769, 4, 1, exif_ifd_offset.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    buf.extend_from_slice(make_str);

    assert_eq!(buf.len() as u32, exif_ifd_offset);
    buf.extend_from_slice(&2u16.to_le_bytes());
    push_le_ifd_entry(
        &mut buf,
        0x927C,
        7,
        maker_note.len() as u32,
        maker_note_offset.to_le_bytes(),
    );
    push_le_ifd_entry(
        &mut buf,
        0xA431,
        2,
        serial_str.len() as u32,
        serial_offset.to_le_bytes(),
    );
    buf.extend_from_slice(&0u32.to_le_bytes());

    assert_eq!(buf.len() as u32, maker_note_offset);
    buf.extend_from_slice(maker_note);
    assert_eq!(buf.len() as u32, serial_offset);
    buf.extend_from_slice(serial_str);
    buf
}

#[test]
fn interactive_export_honors_staged_privacy_clear_and_full_exif_strip() {
    let rgba = RgbaImage::from_pixel(16, 16, Rgba([40, 120, 200, 255]));
    let raw_exif = sample_exif_with_privacy_tags();
    let edits = EditableFields {
        title: Some("Harbor".to_owned()),
        description: Some("Sunset".to_owned()),
        artist: Some("Alice".to_owned()),
        copyright: Some("Copyright Alice".to_owned()),
        gps: Some(GpsCoords {
            latitude: 35.6762,
            longitude: 139.6503,
        }),
        ..EditableFields::default()
    };

    // With `strip_exif: false` + `strip_privacy_on_save: true`, privacy tags (GPS, artist,
    // copyright, MakerNote, serial) are stripped while title, description, and safe camera tags stay.
    let privacy_cleared = super::encode_export_bytes_blocking(
        &rgba,
        &super::ExportOptions {
            format: Format::Jpeg,
            jpeg_quality: 90,
            resize: None,
            strip_exif: false,
        },
        Some(&raw_exif),
        Some(&edits),
        true,
    )
    .expect("privacy-stripped JPEG");
    let cleared_bundle = inspect_bytes(
        &privacy_cleared,
        Format::Jpeg,
        Some(privacy_cleared.len() as u64),
    )
    .expect("inspect privacy-stripped JPEG");
    let kept_exif = cleared_bundle
        .raw_exif
        .as_deref()
        .expect("safe EXIF retained when only stripping privacy");
    assert!(
        !kept_exif
            .windows(b"SECRET-MAKERNOTE".len())
            .any(|w| w == b"SECRET-MAKERNOTE")
    );
    assert!(
        !kept_exif
            .windows(b"SN-998877".len())
            .any(|w| w == b"SN-998877")
    );
    assert!(cleared_bundle.editable.gps.is_none());
    assert!(cleared_bundle.editable.artist.is_none());
    assert!(cleared_bundle.editable.copyright.is_none());
    assert_eq!(cleared_bundle.editable.title.as_deref(), Some("Harbor"));
    assert_eq!(
        cleared_bundle.editable.description.as_deref(),
        Some("Sunset")
    );
    assert_eq!(cleared_bundle.exif.camera_make.as_deref(), Some("Fujifilm"));

    // With `strip_exif: true`, the entire EXIF segment is omitted even when raw EXIF + edits exist.
    let stripped_all = super::encode_export_bytes_blocking(
        &rgba,
        &super::ExportOptions {
            format: Format::Jpeg,
            jpeg_quality: 90,
            resize: None,
            strip_exif: true,
        },
        Some(&raw_exif),
        Some(&edits),
        false,
    )
    .expect("strip-all JPEG");
    let stripped_bundle =
        inspect_bytes(&stripped_all, Format::Jpeg, Some(stripped_all.len() as u64))
            .expect("inspect strip-all JPEG");
    assert!(stripped_bundle.raw_exif.is_none());
    assert!(stripped_bundle.editable.title.is_none());
    assert!(stripped_bundle.editable.description.is_none());
    assert!(stripped_bundle.exif.camera_make.is_none());
}

#[test]
fn direct_save_target_prioritizes_cli_output_over_local_source_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src_path = dir.path().join("input.png");
    let out_path = dir.path().join("output.jpg");
    let (mut doc, _meta) = local_png_doc(&src_path, Vec::new());

    // Without `--output`, local encodable file saves back to itself.
    assert_eq!(
        super::resolve_direct_save_target(&doc, None),
        Some(src_path.clone())
    );

    // With `--output`, `Ctrl+S` targets `--output` instead of overwriting the local input file.
    assert_eq!(
        super::resolve_direct_save_target(&doc, Some(&out_path)),
        Some(out_path.clone())
    );

    // Even when the opened local file is a read-only format (e.g., SVG), `--output out.png`
    // resolves directly to the encodable output path.
    doc.decoded.format = Format::Svg;
    assert_eq!(super::resolve_direct_save_target(&doc, None), None);
    assert_eq!(
        super::resolve_direct_save_target(&doc, Some(&out_path)),
        Some(out_path.clone())
    );

    // A non-encodable `--output` extension (e.g., `.gif`) falls back to the export dialog.
    let gif_out = dir.path().join("unsupported.gif");
    assert_eq!(
        super::resolve_direct_save_target(&doc, Some(&gif_out)),
        None
    );

    // Memory documents also honor `--output`.
    let mem_doc = doc_with_red_square(8, 8);
    assert_eq!(super::resolve_direct_save_target(&mem_doc, None), None);
    assert_eq!(
        super::resolve_direct_save_target(&mem_doc, Some(&out_path)),
        Some(out_path)
    );
}

#[test]
fn lossless_save_without_metadata_edits_preserves_png_xmp_chunk() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("with_xmp.png");
    let (mut doc, meta) = local_png_doc(&path, Vec::new());

    // Inject an `XML:com.adobe.xmp` iTXt chunk into `source_bytes` right before IEND.
    let xmp_data = b"XML:com.adobe.xmp\0\0\0\0\0<x:xmpmeta>KEEP_ON_UNEDITED_SAVE</x:xmpmeta>";
    let mut chunk = Vec::with_capacity(12 + xmp_data.len());
    chunk.extend_from_slice(&(xmp_data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(b"iTXt");
    chunk.extend_from_slice(xmp_data);
    chunk.extend_from_slice(&crc32fast::hash(&chunk[4..]).to_be_bytes());
    let src = doc.decoded.source_bytes.as_ref();
    let iend = src.len() - 12;
    let mut with_xmp = Vec::with_capacity(src.len() + chunk.len());
    with_xmp.extend_from_slice(&src[..iend]);
    with_xmp.extend_from_slice(&chunk);
    with_xmp.extend_from_slice(&src[iend..]);
    fs::write(&path, &with_xmp).expect("write png with xmp");
    doc.decoded.source_bytes = Arc::from(with_xmp);
    if let Origin::LocalFile { stamp, .. } = &mut doc.decoded.origin {
        *stamp = FileStamp::capture(&path).ok();
    }

    let plan = build_save_plan(
        path.clone(),
        SaveMode::Overwrite { expected: None },
        &doc,
        &meta,
        &Preferences::default(),
    );
    assert!(matches!(
        plan,
        SavePlan::LosslessMetadataRewrite { edits: None, .. }
    ));
    let outcome = execute_save_blocking(plan).expect("lossless save");
    assert!(
        outcome
            .source_bytes
            .windows(b"KEEP_ON_UNEDITED_SAVE".len())
            .any(|w| w == b"KEEP_ON_UNEDITED_SAVE"),
        "XMP must remain intact when saving without editable metadata changes"
    );
}
