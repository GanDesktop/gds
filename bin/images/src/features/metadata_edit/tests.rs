use gds::service::image::{
    metadata::{EditableFields, ExifSummary, GpsCoords, MetadataBundle, TechnicalFacts},
    source::Format,
};

use crate::entities::metadata::MetadataState;

use super::clear_privacy_in_draft;

fn sample_bundle(editable: EditableFields) -> MetadataBundle {
    MetadataBundle {
        technical: TechnicalFacts {
            format: Format::Png,
            width: 8,
            height: 8,
            file_bytes: Some(128),
            color_type: "Rgba8".to_owned(),
            has_alpha: true,
            orientation: 1,
            icc_profile_name: None,
            has_icc_profile: false,
            has_embedded_thumbnail: false,
            frame_count: None,
        },
        exif: ExifSummary::default(),
        editable,
        raw_exif: None,
        raw_icc: None,
    }
}

#[test]
fn clear_privacy_in_draft_strips_privacy_fields_and_marks_state_dirty() {
    let editable = EditableFields {
        title: Some("Sunset".to_owned()),
        description: Some("Coastline".to_owned()),
        artist: Some("Alice".to_owned()),
        copyright: Some("Copyright Alice".to_owned()),
        rating: Some(4),
        captured_at: Some("2026:01:02 03:04:05".to_owned()),
        gps: Some(GpsCoords {
            latitude: 37.7749,
            longitude: -122.4194,
        }),
    };
    let mut state = MetadataState::from_bundle(sample_bundle(editable), Vec::new());
    assert!(!state.is_dirty());

    clear_privacy_in_draft(&mut state);
    assert!(state.strip_privacy_on_save);
    assert!(state.is_dirty());
    assert!(state.draft.artist.is_none());
    assert!(state.draft.copyright.is_none());
    assert!(state.draft.gps.is_none());
    assert_eq!(state.draft.title.as_deref(), Some("Sunset"));
    assert_eq!(state.draft.description.as_deref(), Some("Coastline"));
    assert_eq!(state.draft.rating, Some(4));
}

#[test]
fn metadata_state_is_dirty_compares_normalized_draft_against_original() {
    let editable = EditableFields {
        title: Some("Original".to_owned()),
        ..EditableFields::default()
    };
    let mut state = MetadataState::from_bundle(sample_bundle(editable), Vec::new());
    assert!(!state.is_dirty());

    // Whitespace padding or blank optional fields normalize back to the original bundle.
    state.draft.title = Some("  Original  ".to_owned());
    state.draft.description = Some("   ".to_owned());
    assert!(!state.is_dirty());

    // Real content edits mark the metadata state dirty until reverted.
    state.draft.title = Some("Updated".to_owned());
    assert!(state.is_dirty());

    state.draft.title = Some("Original".to_owned());
    state.draft.description = None;
    assert!(!state.is_dirty());

    // Desktop tag edits mark state dirty independently of container fields.
    state.tags_dirty = true;
    assert!(state.is_dirty());
}
