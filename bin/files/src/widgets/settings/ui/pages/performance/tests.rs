use std::path::PathBuf;

use super::*;

#[test]
fn performance_form_projects_applies_and_resets_without_touching_basic_settings() {
    let mut source = FilesPreferences::default();
    assert!(PerformanceForm::from(&source).is_default());

    source.streaming.initial_delay_ms = 200;
    source.streaming.interval_ms = 400;
    source.streaming.min_entries = 350;
    source.probe_budget = 512;
    source.enrichment.content_probing = false;
    source.enrichment.max_concurrent_batches = 8;
    source.enrichment.batch_size = 64;
    source.enrichment.child_count_limit = 2500;
    source.enrichment.priority_limit = 256;
    source.enrichment.coalesce_ms = 64;
    source.enrichment.reorder_coalesce_ms = 300;
    source.enrichment.coalesce_max_updates = 1024;
    source.preview.workers = 4;
    source.preview.cache_entries = 512;
    source.preview.cache_mib = 256;
    source.preview.max_thumbnail_source_mib = 64;
    source.preview.external_thumbnail_timeout_secs = 20;
    source.watching.debounce_ms = 250;
    source.watching.incremental_limit = 512;
    source.transfer.local_buffer_kib = 128;
    source.transfer.remote_buffer_kib = 256;

    let custom_form = PerformanceForm::from(&source);
    assert!(!custom_form.is_default());

    let mut target = FilesPreferences {
        show_hidden: true,
        auto_focus_search: false,
        ..Default::default()
    };
    target.sidebar.show_volumes = false;
    target
        .volume_mount_points
        .insert("uuid-1".into(), PathBuf::from("/mnt/data"));

    assert!(custom_form.apply_to(&mut target));
    assert!(!custom_form.apply_to(&mut target));

    assert_eq!(target.streaming, source.streaming);
    assert_eq!(target.probe_budget, source.probe_budget);
    assert_eq!(target.enrichment, source.enrichment);
    assert_eq!(target.preview, source.preview);
    assert_eq!(target.watching, source.watching);
    assert_eq!(target.transfer, source.transfer);

    assert!(PerformanceForm::default().apply_to(&mut target));
    let defaults = FilesPreferences::default();
    assert_eq!(target.streaming, defaults.streaming);
    assert_eq!(target.probe_budget, defaults.probe_budget);
    assert_eq!(target.enrichment, defaults.enrichment);
    assert_eq!(target.preview, defaults.preview);
    assert_eq!(target.watching, defaults.watching);
    assert_eq!(target.transfer, defaults.transfer);
    assert!(target.show_hidden);
    assert!(!target.auto_focus_search);
    assert!(!target.sidebar.show_volumes);
    assert_eq!(
        target.volume_mount_points.get("uuid-1"),
        Some(&PathBuf::from("/mnt/data"))
    );
}
