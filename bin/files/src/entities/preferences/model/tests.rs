use super::*;

#[test]
fn performance_preferences_skip_defaults_and_roundtrip_toml() {
    let defaults = Preferences::default();
    let serialized_default =
        toml::to_string_pretty(&defaults).expect("serialize default preferences");
    assert!(!serialized_default.contains("probe_budget"));
    assert!(!serialized_default.contains("[files.streaming]"));
    assert!(!serialized_default.contains("[files.enrichment]"));
    assert!(!serialized_default.contains("[files.preview]"));
    assert!(!serialized_default.contains("[files.watching]"));
    assert!(!serialized_default.contains("[files.transfer]"));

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
    let serialized = toml::to_string_pretty(&custom).expect("serialize custom preferences");
    assert!(serialized.contains("probe_budget = 512"));
    assert!(serialized.contains("[files.streaming]"));
    assert!(serialized.contains("[files.enrichment]"));
    assert!(serialized.contains("[files.preview]"));
    assert!(serialized.contains("[files.watching]"));
    assert!(serialized.contains("[files.transfer]"));

    let parsed: Preferences = toml::from_str(&serialized).expect("deserialize custom preferences");
    assert_eq!(parsed.files.probe_budget, custom.files.probe_budget);
    assert_eq!(parsed.files.streaming, custom.files.streaming);
    assert_eq!(parsed.files.enrichment, custom.files.enrichment);
    assert_eq!(parsed.files.preview, custom.files.preview);
    assert_eq!(parsed.files.watching, custom.files.watching);
    assert_eq!(parsed.files.transfer, custom.files.transfer);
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
    assert!(!legacy.thumbnailers.enabled);
    assert_eq!(
        legacy.thumbnailers.use_bwrap,
        gds::service::file_inspection::ExternalThumbnailers::BWRAP_SUPPORTED
    );
    assert_eq!(legacy.thumbnailers.commands.bwrap, None);
}

#[test]
fn thumbnailer_preferences_roundtrip_toml() {
    let mut prefs = Preferences::default();
    prefs.thumbnailers.enabled = true;
    prefs.thumbnailers.use_bwrap = false;
    prefs.thumbnailers.commands.bwrap = Some(std::path::PathBuf::from("/run/wrappers/bin/bwrap"));
    let encoded = toml::to_string_pretty(&prefs).expect("serialize thumbnailer preferences");
    assert!(encoded.contains("[thumbnailers]"));
    assert!(encoded.contains("enabled = true"));
    assert!(encoded.contains("use_bwrap = false"));
    assert!(encoded.contains("/run/wrappers/bin/bwrap"));
    let decoded: Preferences =
        toml::from_str(&encoded).expect("deserialize thumbnailer preferences");
    assert_eq!(decoded.thumbnailers, prefs.thumbnailers);
}

#[test]
fn icon_theme_preferences_skip_default_and_roundtrip_system_and_custom() {
    assert_eq!(
        Preferences::default().icon_theme,
        icon_theme::Source::Lucide
    );
    let default_toml =
        toml::to_string_pretty(&Preferences::default()).expect("serialize default prefs");
    assert!(!default_toml.contains("icon_theme"));

    let system = Preferences {
        icon_theme: icon_theme::Source::System,
        ..Default::default()
    };
    let system_toml = toml::to_string_pretty(&system).expect("serialize system prefs");
    assert!(system_toml.contains("icon_theme = \"system\""));
    let decoded_system: Preferences =
        toml::from_str(&system_toml).expect("deserialize system prefs");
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
