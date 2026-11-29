use std::{collections::BTreeMap, path::PathBuf};

use crate::appearance::theme::{
    Source, SourceKind,
    provider::custom::{Entry, Metadata},
};

use super::{
    custom_theme_options, custom_theme_selected_key, effective_source_kind,
    resolve_custom_theme_key, system_option_disabled,
};

fn entry(path: PathBuf, name: &str) -> Entry {
    Entry {
        path,
        metadata: Metadata {
            name: name.to_owned(),
            schema_version: Some(1),
            author: None,
            i18n: BTreeMap::new(),
        },
    }
}

#[test]
fn unprobed_system_availability_preserves_system_source_and_keeps_option_enabled() {
    assert!(!system_option_disabled(None));
    assert!(!system_option_disabled(Some(true)));
    assert!(system_option_disabled(Some(false)));

    assert_eq!(
        effective_source_kind(&Source::System, false, None),
        SourceKind::System,
        "None (async probe in flight) must never coerce Source::System to Builtin"
    );
    assert_eq!(
        effective_source_kind(&Source::System, false, Some(true)),
        SourceKind::System
    );
    assert_eq!(
        effective_source_kind(&Source::System, false, Some(false)),
        SourceKind::Builtin
    );
    assert_eq!(
        effective_source_kind(&Source::Builtin, true, Some(true)),
        SourceKind::Custom
    );
    assert_eq!(
        effective_source_kind(&Source::Custom(PathBuf::from("nord.toml")), false, None),
        SourceKind::Custom
    );
}

#[test]
fn custom_theme_option_keys_map_losslessly_back_to_exact_paths() {
    let entries = Ok(vec![
        entry(PathBuf::from("personal/bamboo.toml"), "Bamboo"),
        entry(PathBuf::from("nord.toml"), "Nord"),
    ]);

    let source = Source::Custom(PathBuf::from("nord.toml"));
    let selected = custom_theme_selected_key(&source, &entries);
    assert_eq!(selected, "catalog:1");
    assert_eq!(
        resolve_custom_theme_key(&selected, &source, &entries),
        Some(PathBuf::from("nord.toml"))
    );
    assert_eq!(
        resolve_custom_theme_key("catalog:0", &source, &entries),
        Some(PathBuf::from("personal/bamboo.toml"))
    );

    let options = custom_theme_options(&source, &entries, "en-US");
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].value, "catalog:0");
    assert_eq!(options[1].value, "catalog:1");

    // An active path missing from the catalogue gets the opaque "current" key and resolves losslessly.
    let missing = Source::Custom(PathBuf::from("removed/legacy.toml"));
    let missing_key = custom_theme_selected_key(&missing, &entries);
    assert_eq!(missing_key, "current");
    assert_eq!(
        resolve_custom_theme_key(&missing_key, &missing, &entries),
        Some(PathBuf::from("removed/legacy.toml"))
    );
    let options_with_missing = custom_theme_options(&missing, &entries, "en-US");
    assert_eq!(options_with_missing.len(), 3);
    assert_eq!(options_with_missing[2].value, "current");
}

#[cfg(unix)]
#[test]
fn custom_theme_option_keys_never_collide_or_corrupt_non_utf8_paths() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let path_a = PathBuf::from(OsString::from_vec(b"theme_\xfe.toml".to_vec()));
    let path_b = PathBuf::from(OsString::from_vec(b"theme_\xff.toml".to_vec()));
    // Confirm both would have collided under lossy stringification.
    assert_eq!(path_a.to_string_lossy(), path_b.to_string_lossy());

    let entries = Ok(vec![
        entry(path_a.clone(), "Theme A"),
        entry(path_b.clone(), "Theme B"),
    ]);
    let source = Source::Custom(path_b.clone());

    let selected = custom_theme_selected_key(&source, &entries);
    assert_eq!(selected, "catalog:1");
    assert_eq!(
        resolve_custom_theme_key("catalog:0", &source, &entries),
        Some(path_a)
    );
    assert_eq!(
        resolve_custom_theme_key("catalog:1", &source, &entries),
        Some(path_b)
    );

    let options = custom_theme_options(&source, &entries, "en-US");
    assert_eq!(options.len(), 2);
    assert_ne!(options[0].value, options[1].value);
}
