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

#[test]
fn parse_captured_at_validates_exif_timestamp_format_and_calendar_bounds() {
    assert_eq!(super::parse_captured_at("   "), Ok(None));
    assert_eq!(
        super::parse_captured_at(" 2024:02:29 23:59:59 "),
        Ok(Some("2024:02:29 23:59:59".to_owned()))
    );
    assert_eq!(
        super::parse_captured_at("2026-01-02 03:04:05"),
        Err(super::CapturedAtError::InvalidFormat)
    );
    assert_eq!(
        super::parse_captured_at("2025:02:29 12:00:00"),
        Err(super::CapturedAtError::OutOfRange)
    );
    assert_eq!(
        super::parse_captured_at("2026:13:01 00:00:00"),
        Err(super::CapturedAtError::OutOfRange)
    );
    assert_eq!(
        super::parse_captured_at("2026:01:01 24:00:00"),
        Err(super::CapturedAtError::OutOfRange)
    );
}

#[test]
fn parse_gps_pair_and_format_gps_coord_validate_ranges_and_pairs() {
    assert_eq!(super::parse_gps_pair("", "  "), Ok(None));
    assert_eq!(
        super::parse_gps_pair("31.2304", ""),
        Err(super::GpsParseError::IncompletePair)
    );
    assert_eq!(
        super::parse_gps_pair("", "121.4737"),
        Err(super::GpsParseError::IncompletePair)
    );
    assert_eq!(
        super::parse_gps_pair("90.1", "10.0"),
        Err(super::GpsParseError::InvalidLatitude)
    );
    assert_eq!(
        super::parse_gps_pair("10.0", "-180.5"),
        Err(super::GpsParseError::InvalidLongitude)
    );
    assert_eq!(
        super::parse_gps_pair("31.2304", "121.4737"),
        Ok(Some(GpsCoords {
            latitude: 31.2304,
            longitude: 121.4737,
        }))
    );
    assert_eq!(super::format_gps_coord(31.2304), "31.2304");
    assert_eq!(super::format_gps_coord(36.0), "36");
    assert_eq!(super::format_gps_coord(-0.0), "0");
}

#[test]
fn merge_and_validate_tags_flushes_draft_deduplicates_and_rejects_control_characters() {
    assert_eq!(super::merge_and_validate_tags(&[], "  "), Ok(Vec::new()));
    assert_eq!(
        super::merge_and_validate_tags(
            &["travel".to_owned(), "sunset".to_owned()],
            "Travel,  night ; dusk"
        ),
        Ok(vec![
            "travel".to_owned(),
            "sunset".to_owned(),
            "night".to_owned(),
            "dusk".to_owned(),
        ])
    );
    assert!(super::merge_and_validate_tags(&[], "bad\ntag").is_err());
    assert!(super::merge_and_validate_tags(&["bad\ntag".to_owned()], "").is_err());
}

#[test]
fn apply_metadata_draft_disarms_privacy_strip_when_user_sets_privacy_fields() {
    let mut state =
        MetadataState::from_bundle(sample_bundle(EditableFields::default()), Vec::new());
    clear_privacy_in_draft(&mut state);
    assert!(state.strip_privacy_on_save);

    // Editing only title keeps privacy stripping staged.
    let changed = super::apply_metadata_draft(
        &mut state,
        EditableFields {
            title: Some("Harbor".to_owned()),
            ..EditableFields::default()
        },
        vec!["coast".to_owned()],
    );
    assert!(changed);
    assert!(state.strip_privacy_on_save);
    assert!(state.tags_dirty);
    assert_eq!(state.tags, vec!["coast"]);

    // Explicitly entering an artist disarms staged privacy stripping so the edit survives save.
    let changed = super::apply_metadata_draft(
        &mut state,
        EditableFields {
            title: Some("Harbor".to_owned()),
            artist: Some("Alice".to_owned()),
            ..EditableFields::default()
        },
        vec!["coast".to_owned()],
    );
    assert!(changed);
    assert!(!state.strip_privacy_on_save);
    assert_eq!(state.draft.artist.as_deref(), Some("Alice"));
}
