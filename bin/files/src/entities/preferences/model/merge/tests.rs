use std::path::PathBuf;

use super::*;

#[test]
fn merge_preserves_disjoint_external_fields_and_applies_local_edits() {
    let base = Preferences::default();

    let mut disk = base.clone();
    disk.files.show_hidden = true;
    disk.files.streaming.initial_delay_ms = 80;
    disk.files
        .volume_mount_points
        .insert("disk-vol".into(), PathBuf::from("/mnt/disk"));
    disk.terminal.font_size = 16.0;

    let mut local = base.clone();
    local.files.sidebar.show_volumes = true;
    local.files.streaming.min_entries = 250;
    local
        .files
        .volume_mount_points
        .insert("local-vol".into(), PathBuf::from("/mnt/local"));

    let merged = Preferences::merge(&base, &local, &disk);
    assert!(merged.files.show_hidden);
    assert!(merged.files.sidebar.show_volumes);
    assert_eq!(merged.files.streaming.initial_delay_ms, 80);
    assert_eq!(merged.files.streaming.min_entries, 250);
    assert_eq!(merged.terminal.font_size, 16.0);
    assert_eq!(
        merged.files.volume_mount_points.get("disk-vol"),
        Some(&PathBuf::from("/mnt/disk"))
    );
    assert_eq!(
        merged.files.volume_mount_points.get("local-vol"),
        Some(&PathBuf::from("/mnt/local"))
    );
}

#[test]
fn merge_prefers_explicit_local_edit_on_same_field_conflict_and_respects_map_deletions() {
    let mut base = Preferences::default();
    base.files
        .volume_mount_points
        .insert("keep-remove-disk".into(), PathBuf::from("/mnt/a"));
    base.files
        .volume_mount_points
        .insert("remove-local".into(), PathBuf::from("/mnt/b"));

    let mut disk = base.clone();
    disk.files.sidebar.show_volumes = false;
    disk.appearance.mode = theme::ModePreference::Light;
    disk.files.volume_mount_points.remove("keep-remove-disk");

    let mut local = base.clone();
    local.files.sidebar.show_volumes = true;
    local.appearance.mode = theme::ModePreference::Dark;
    local.files.volume_mount_points.remove("remove-local");

    let merged = Preferences::merge(&base, &local, &disk);
    assert!(merged.files.sidebar.show_volumes);
    assert_eq!(merged.appearance.mode, theme::ModePreference::Dark);
    assert!(merged.files.volume_mount_points.is_empty());
}
