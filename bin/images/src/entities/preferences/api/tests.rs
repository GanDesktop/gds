use std::fs;

use gds::persistence::settings::SettingsError;

use super::{Preferences, read_startup_from};

#[test]
fn corrupt_toml_returns_default_and_notice_without_overwriting_disk() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.toml");
    let corrupt = "default_jpeg_quality = [broken\n";
    fs::write(&path, corrupt).expect("write corrupt config");

    let mut loaded = read_startup_from(path.clone());
    assert_eq!(loaded.preferences, Preferences::default());
    assert!(loaded.notice.is_some());

    // Subsequent preference writes must refuse to overwrite the corrupt file on disk.
    loaded.preferences.inspector_open = false;
    let err = loaded
        .store
        .save(&loaded.preferences)
        .expect_err("corrupt config must not be overwritten");
    assert!(matches!(err, SettingsError::Parse { .. }));
    assert_eq!(
        fs::read_to_string(&path).expect("re-read disk config"),
        corrupt
    );

    // Once the user repairs or removes the broken file, saving recovers automatically.
    fs::remove_file(&path).expect("remove corrupt config");
    loaded
        .store
        .save(&loaded.preferences)
        .expect("save recovers after corrupt file removal");
    let saved: Preferences =
        toml::from_str(&fs::read_to_string(&path).expect("read recovered config"))
            .expect("parse recovered config");
    assert!(!saved.inspector_open);
}

#[test]
fn unreadable_config_degrades_cleanly_at_startup_and_refuses_overwrite() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.toml");
    fs::create_dir(&path).expect("create directory at settings path");

    let mut loaded = read_startup_from(path.clone());
    assert_eq!(loaded.preferences, Preferences::default());
    assert!(loaded.notice.is_some());

    loaded.preferences.filmstrip_open = false;
    let err = loaded
        .store
        .save(&loaded.preferences)
        .expect_err("unreadable path must fail save without clobbering");
    assert!(matches!(err, SettingsError::Persistence(_)));
    assert!(path.is_dir());
}

#[test]
fn missing_file_returns_defaults_without_creating_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("missing.toml");

    let mut loaded = read_startup_from(path.clone());
    assert_eq!(loaded.preferences, Preferences::default());
    assert!(loaded.notice.is_none());
    assert!(!path.exists());

    loaded.preferences.checkerboard_backdrop = false;
    loaded
        .store
        .save(&loaded.preferences)
        .expect("save new config");
    assert!(path.exists());
}
