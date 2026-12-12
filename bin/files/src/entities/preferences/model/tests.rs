use super::*;

#[test]
fn performance_preferences_skip_defaults_and_roundtrip_toml() {
    let defaults = Preferences::default();
    let encoded_default = toml::Value::try_from(&defaults).expect("serialize defaults");
    let files = encoded_default["files"]
        .as_table()
        .expect("Files preferences");
    assert!(!files.contains_key("probe_budget"));
    assert!(!files.contains_key("streaming"));
    assert!(!files.contains_key("enrichment"));
    assert!(!files.contains_key("preview"));
    assert!(!files.contains_key("watching"));
    assert!(!files.contains_key("transfer"));

    let parsed_empty: Preferences = toml::from_str("").expect("deserialize empty TOML");
    assert_eq!(parsed_empty, defaults);

    let mut custom = Preferences::default();
    custom.files.probe_budget = 512;
    custom.files.streaming = StreamingPreferences {
        initial_delay_ms: 80,
        interval_ms: 200,
        min_entries: 150,
    };
    custom.files.enrichment = EnrichmentPreferences {
        content_probing: false,
        priority_limit: 96,
        coalesce_ms: 24,
        reorder_coalesce_ms: 120,
        coalesce_max_updates: 256,
        max_concurrent_batches: 6,
        batch_size: 48,
        child_count_limit: 2500,
    };
    custom.files.preview = PreviewPreferences {
        workers: 4,
        cache_entries: 512,
        cache_mib: 256,
        max_thumbnail_source_mib: 64,
        external_thumbnail_timeout_secs: 20,
    };
    custom.files.watching = WatchingPreferences {
        debounce_ms: 300,
        incremental_limit: 512,
    };
    custom.files.transfer = TransferPreferences {
        local_buffer_kib: 128,
        remote_buffer_kib: 256,
    };
    let encoded = toml::Value::try_from(&custom).expect("serialize custom preferences");
    let files = &encoded["files"];
    assert_eq!(files["probe_budget"].as_integer(), Some(512));
    assert!(files["streaming"].is_table());
    assert!(files["enrichment"].is_table());
    assert!(files["preview"].is_table());
    assert!(files["watching"].is_table());
    assert!(files["transfer"].is_table());
    let parsed: Preferences = encoded.try_into().expect("deserialize custom preferences");
    assert_eq!(parsed.files, custom.files);
}

#[test]
fn sidebar_preferences_default_quick_access_visible_for_legacy_toml() {
    let legacy: Preferences = toml::from_str(
        r#"
[files.preview]
video_thumbnail_timeout_secs = 24

[files.sidebar]
show_volumes = true
locations_collapsed = true
"#,
    )
    .expect("deserialize legacy sidebar preferences");
    assert_eq!(legacy.files.preview.external_thumbnail_timeout_secs, 24);
    assert!(legacy.files.sidebar.show_quick_access);
    assert!(!legacy.files.sidebar.quick_access_collapsed);
    assert!(legacy.files.sidebar.show_volumes);
    assert!(legacy.files.sidebar.locations_collapsed);
    assert!(legacy.thumbnailers.enabled);
    assert_eq!(
        legacy.thumbnailers.use_bwrap,
        gds::service::file_inspection::ExternalThumbnailers::BWRAP_SUPPORTED
    );
    assert_eq!(legacy.thumbnailers.commands.bwrap, None);
}

#[test]
fn thumbnailer_preferences_roundtrip_toml() {
    let mut prefs: Preferences = toml::from_str("[thumbnailers]").expect("load missing settings");
    assert!(prefs.thumbnailers.enabled);
    prefs.thumbnailers.enabled = false;
    prefs.thumbnailers.use_bwrap = false;
    prefs.thumbnailers.commands.bwrap = Some(std::path::PathBuf::from("/run/wrappers/bin/bwrap"));
    let encoded = toml::Value::try_from(&prefs).expect("serialize thumbnailers");
    let thumbnailers = &encoded["thumbnailers"];
    assert_eq!(thumbnailers["enabled"].as_bool(), Some(false));
    assert_eq!(thumbnailers["use_bwrap"].as_bool(), Some(false));
    assert_eq!(
        thumbnailers["bwrap"].as_str(),
        Some("/run/wrappers/bin/bwrap")
    );
    let decoded: Preferences = encoded.try_into().expect("deserialize thumbnailers");
    assert_eq!(decoded.thumbnailers, prefs.thumbnailers);
}

#[test]
fn icon_theme_preferences_skip_default_and_roundtrip_system_and_custom() {
    assert_eq!(
        Preferences::default().icon_theme,
        icon_theme::Source::Lucide
    );
    let defaults = toml::Value::try_from(Preferences::default()).expect("serialize defaults");
    assert!(defaults.get("icon_theme").is_none());

    let system = Preferences {
        icon_theme: icon_theme::Source::System,
        ..Default::default()
    };
    let encoded = toml::Value::try_from(&system).expect("serialize system preferences");
    assert_eq!(encoded["icon_theme"].as_str(), Some("system"));
    let decoded_system: Preferences = encoded.try_into().expect("deserialize system preferences");
    assert_eq!(decoded_system.icon_theme, icon_theme::Source::System);

    let custom = Preferences {
        icon_theme: icon_theme::Source::Custom("breeze-dark".into()),
        ..Default::default()
    };
    let custom_toml = toml::to_string_pretty(&custom).expect("serialize custom prefs");
    let decoded_custom: Preferences =
        toml::from_str(&custom_toml).expect("deserialize custom prefs");
    assert_eq!(
        decoded_custom.icon_theme,
        icon_theme::Source::Custom("breeze-dark".into())
    );
}

#[test]
fn transfer_buffer_bytes_clamps_floor_and_ceiling_including_toml_values() {
    let tiny = TransferPreferences {
        local_buffer_kib: 0,
        remote_buffer_kib: 1,
    };
    assert_eq!(
        tiny.local_buffer_bytes(),
        TransferPreferences::MIN_BUFFER_BYTES
    );
    assert_eq!(
        tiny.remote_buffer_bytes(),
        TransferPreferences::MIN_BUFFER_BYTES
    );

    let valid = TransferPreferences {
        local_buffer_kib: 64,
        remote_buffer_kib: TransferPreferences::MAX_BUFFER_KIB,
    };
    assert_eq!(valid.local_buffer_bytes(), 64 * 1024);
    assert_eq!(
        valid.remote_buffer_bytes(),
        TransferPreferences::MAX_BUFFER_BYTES
    );

    let huge = TransferPreferences {
        local_buffer_kib: TransferPreferences::MAX_BUFFER_KIB + 1,
        remote_buffer_kib: usize::MAX,
    };
    assert_eq!(
        huge.local_buffer_bytes(),
        TransferPreferences::MAX_BUFFER_BYTES
    );
    assert_eq!(
        huge.remote_buffer_bytes(),
        TransferPreferences::MAX_BUFFER_BYTES
    );

    let from_toml: Preferences = toml::from_str(
        r#"
[files.transfer]
local_buffer_kib = 999999999
remote_buffer_kib = 0
"#,
    )
    .expect("deserialize out-of-range transfer buffer settings");
    assert_eq!(
        from_toml.files.transfer.local_buffer_bytes(),
        TransferPreferences::MAX_BUFFER_BYTES
    );
    assert_eq!(
        from_toml.files.transfer.remote_buffer_bytes(),
        TransferPreferences::MIN_BUFFER_BYTES
    );
}
