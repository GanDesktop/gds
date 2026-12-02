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
        source::{FileStamp, Format, MemoryOrigin, Origin},
    },
};
use image::{Rgba, RgbaImage};

use crate::{
    entities::{
        document::{
            AnnotationId, AnnotationItem, AnnotationKind, CompleteComposite, DocumentState,
            RgbaColor,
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
            fill: Some(RgbaColor::BLUE),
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
            fill: Some(RgbaColor::GREEN),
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
            has_embedded_thumbnail: false,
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
        was_color_managed: false,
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
    file_tags::change(&src_path, "external", true).expect("add external tag");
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
        was_color_managed: false,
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
