use std::fs;

use serde::{Deserialize, Serialize};

use super::{SettingsError, SettingsStore};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct SampleSettings {
    alpha: u32,
    beta: String,
}

impl Default for SampleSettings {
    fn default() -> Self {
        Self {
            alpha: 1,
            beta: "default".to_owned(),
        }
    }
}

impl SampleSettings {
    fn merge(base: &Self, local: &Self, disk: &Self) -> Self {
        Self {
            alpha: if local.alpha != base.alpha {
                local.alpha
            } else {
                disk.alpha
            },
            beta: if local.beta != base.beta {
                local.beta.clone()
            } else {
                disk.beta.clone()
            },
        }
    }
}

#[test]
fn startup_missing_and_valid_round_trip() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.toml");

    let mut startup = SettingsStore::<SampleSettings>::read_startup(path.clone());
    assert_eq!(startup.settings, SampleSettings::default());
    assert!(startup.notice.is_none());

    let updated = SampleSettings {
        alpha: 7,
        beta: "saved".to_owned(),
    };
    startup.store.save(&updated).expect("create settings file");

    let reloaded = SettingsStore::<SampleSettings>::read_startup(path);
    assert_eq!(reloaded.settings, updated);
    assert!(reloaded.notice.is_none());
}

#[test]
fn corrupt_and_unreadable_startup_preserves_disk_and_recovers_once_fixed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let corrupt_path = dir.path().join("corrupt.toml");
    let broken = "alpha = [unclosed\n";
    fs::write(&corrupt_path, broken).expect("write corrupt TOML");

    let mut startup = SettingsStore::<SampleSettings>::read_startup(corrupt_path.clone());
    assert_eq!(startup.settings, SampleSettings::default());
    assert!(startup.notice.is_some());

    let desired = SampleSettings {
        alpha: 9,
        beta: "local".to_owned(),
    };
    let err = startup
        .store
        .save(&desired)
        .expect_err("saving must not clobber corrupt TOML");
    assert!(matches!(err, SettingsError::Parse { .. }));
    assert_eq!(
        fs::read_to_string(&corrupt_path).expect("corrupt file untouched"),
        broken
    );

    // Removing the corrupt file lets the store recover automatically on the next save.
    fs::remove_file(&corrupt_path).expect("remove corrupt file");
    startup
        .store
        .save(&desired)
        .expect("save recovers after corrupt file is removed");
    assert_eq!(
        SettingsStore::<SampleSettings>::read_startup(corrupt_path).settings,
        desired
    );

    // An unreadable path (e.g. a directory at the config path) degrades with a notice
    // rather than panicking or clobbering.
    let dir_path = dir.path().join("directory-not-file.toml");
    fs::create_dir(&dir_path).expect("create blocking directory");
    let mut unreadable = SettingsStore::<SampleSettings>::read_startup(dir_path);
    assert_eq!(unreadable.settings, SampleSettings::default());
    assert!(unreadable.notice.is_some());
    assert!(unreadable.store.save(&desired).is_err());
}

#[test]
fn three_way_merge_reconciles_non_overlapping_concurrent_edits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.toml");

    let initial = SampleSettings::default();
    fs::write(&path, toml::to_string_pretty(&initial).expect("serialize"))
        .expect("seed initial settings");

    let mut store_a = SettingsStore::<SampleSettings>::read_startup(path.clone()).store;
    let mut store_b = SettingsStore::<SampleSettings>::read_startup(path.clone()).store;

    let edit_a = SampleSettings {
        alpha: 42,
        ..initial.clone()
    };
    store_a
        .save_with_merge(&edit_a, SampleSettings::merge)
        .expect("writer A commits alpha");

    let edit_b = SampleSettings {
        beta: "from-b".to_owned(),
        ..initial
    };
    store_b
        .save_with_merge(&edit_b, SampleSettings::merge)
        .expect("writer B reconciles CAS conflict via 3-way merge");

    let final_state = SettingsStore::<SampleSettings>::read_startup(path).settings;
    assert_eq!(
        final_state,
        SampleSettings {
            alpha: 42,
            beta: "from-b".to_owned(),
        }
    );
}
