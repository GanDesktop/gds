use std::{cell::Cell, fs, os::unix::fs::symlink, sync::Mutex};

use super::{Catalog, QueriedInstalled, cached_installed_families_with};

fn sample_env(fc_path: &str) -> Vec<(String, Option<String>)> {
    vec![("FONTCONFIG_PATH".to_owned(), Some(fc_path.to_owned()))]
}

#[test]
fn installed_families_memory_cache_hits_and_invalidates_on_stamp_or_env_change() {
    let temp = tempfile::tempdir().expect("temp dir");
    let watched_conf = temp.path().join("fonts.conf");
    let target_a = temp.path().join("10-a.conf");
    let target_b = temp.path().join("10-b.conf");
    let watched_link = temp.path().join("10-active.conf");
    let user_font_dir = temp.path().join("user-fonts");

    fs::write(&watched_conf, b"<fontconfig/>").expect("write watched conf");
    fs::write(&target_a, b"a").expect("write target a");
    fs::write(&target_b, b"b").expect("write target b");
    symlink(&target_a, &watched_link).expect("create watched symlink");

    let watched = vec![
        watched_conf.clone(),
        watched_link.clone(),
        user_font_dir.clone(),
    ];
    let cache = Mutex::new(None);
    let queries = Cell::new(0_usize);

    let cold = cached_installed_families_with(
        &cache,
        || sample_env("/etc/fonts"),
        || {
            queries.set(queries.get() + 1);
            QueriedInstalled {
                families: vec!["Inter".to_owned(), "Sarasa UI SC".to_owned()],
                watched: watched.clone(),
            }
        },
    );
    assert_eq!(queries.get(), 1);
    assert_eq!(cold, vec!["Inter".to_owned(), "Sarasa UI SC".to_owned()]);

    let hit = cached_installed_families_with(
        &cache,
        || sample_env("/etc/fonts"),
        || {
            queries.set(queries.get() + 1);
            QueriedInstalled {
                families: vec!["Unexpected".to_owned()],
                watched: watched.clone(),
            }
        },
    );
    assert_eq!(queries.get(), 1);
    assert_eq!(hit, cold);

    let env_miss = cached_installed_families_with(
        &cache,
        || sample_env("/custom/fonts"),
        || {
            queries.set(queries.get() + 1);
            QueriedInstalled {
                families: vec!["Noto Sans".to_owned()],
                watched: watched.clone(),
            }
        },
    );
    assert_eq!(queries.get(), 2);
    assert_eq!(env_miss, vec!["Noto Sans".to_owned()]);

    fs::write(&watched_conf, b"<fontconfig><!-- changed --></fontconfig>")
        .expect("modify watched conf");
    let conf_miss = cached_installed_families_with(
        &cache,
        || sample_env("/custom/fonts"),
        || {
            queries.set(queries.get() + 1);
            QueriedInstalled {
                families: vec!["IBM Plex Sans".to_owned(), "Noto Sans".to_owned()],
                watched: watched.clone(),
            }
        },
    );
    assert_eq!(queries.get(), 3);
    assert_eq!(
        conf_miss,
        vec!["IBM Plex Sans".to_owned(), "Noto Sans".to_owned()]
    );

    fs::create_dir(&user_font_dir).expect("create watched font dir");
    let dir_miss = cached_installed_families_with(
        &cache,
        || sample_env("/custom/fonts"),
        || {
            queries.set(queries.get() + 1);
            QueriedInstalled {
                families: vec!["JetBrains Mono".to_owned()],
                watched: watched.clone(),
            }
        },
    );
    assert_eq!(queries.get(), 4);
    assert_eq!(dir_miss, vec!["JetBrains Mono".to_owned()]);

    fs::remove_file(&watched_link).expect("remove old symlink");
    symlink(&target_b, &watched_link).expect("retarget symlink");
    let link_miss = cached_installed_families_with(
        &cache,
        || sample_env("/custom/fonts"),
        || {
            queries.set(queries.get() + 1);
            QueriedInstalled {
                families: vec!["Fira Code".to_owned()],
                watched: watched.clone(),
            }
        },
    );
    assert_eq!(queries.get(), 5);
    assert_eq!(link_miss, vec!["Fira Code".to_owned()]);
}

#[test]
fn live_installed_families_cache_returns_identical_sorted_families() {
    let catalog = Catalog::default();
    let first = catalog.installed_families();
    let second = catalog.installed_families();
    assert_eq!(first, second);
    let mut sorted = first.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(first, sorted);
}

#[test]
fn default_family_memory_cache_rechecks_configuration_and_environment_without_a_disk_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fonts.conf");
    let queried = |family: &str| super::QueriedFamilies {
        sans_serif: family.to_owned(),
        monospace: "Mono".to_owned(),
        watched: vec![path.clone()],
    };
    let mut slot = None;
    fs::write(&path, "original").unwrap();
    let initial = super::load_defaults(&mut slot, None, sample_env("a"), || queried("First"));
    let reused = super::load_defaults(&mut slot, None, sample_env("a"), || panic!("cache hit"));
    assert_eq!(reused.sans_serif, initial.sans_serif);
    fs::write(&path, "modified configuration").unwrap();
    let updated = super::load_defaults(&mut slot, None, sample_env("a"), || queried("Updated"));
    assert_eq!(updated.sans_serif, "Updated");
    let env_changed =
        super::load_defaults(&mut slot, None, sample_env("b"), || queried("Override"));
    assert_eq!(env_changed.sans_serif, "Override");
}
