use gds::i18n;
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use gds::ui::settings::{self, NumberRange, SettingResetProps};
use gds::ui::{IconButtonProps, IconName, IconProps};
use zgui::prelude::*;
use zgui::view::install_stylesheet;
use zgui::{include_css, view};
use zgui_ui_primitives::Binding;

use crate::entities::preferences::{FilesPreferences, TransferPreferences};

const PERFORMANCE_SHEET: &str = "gds-files-settings-performance";
const PERFORMANCE_CSS: &str = include_css!("performance.css");

/// Form model for GDS Files runtime performance parameters displayed on [`super::Page::Performance`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::widgets::settings::ui) struct PerformanceForm {
    pub stream_initial_delay_ms: u64,
    pub stream_interval_ms: u64,
    pub stream_min_entries: usize,
    pub content_probing: bool,
    pub probe_budget: usize,
    pub enrich_max_concurrent_batches: usize,
    pub enrich_batch_size: usize,
    pub child_count_limit: u32,
    pub enrich_priority_limit: usize,
    pub enrich_coalesce_ms: u64,
    pub enrich_reorder_coalesce_ms: u64,
    pub enrich_coalesce_max_updates: usize,
    pub preview_workers: usize,
    pub preview_cache_entries: usize,
    pub preview_cache_mib: usize,
    pub max_thumbnail_source_mib: u64,
    pub external_thumbnail_timeout_secs: u64,
    pub watch_debounce_ms: u64,
    pub watch_incremental_limit: usize,
    pub local_copy_buffer_kib: usize,
    pub remote_transfer_buffer_kib: usize,
}

impl From<&FilesPreferences> for PerformanceForm {
    fn from(files: &FilesPreferences) -> Self {
        Self {
            stream_initial_delay_ms: files.streaming.initial_delay_ms,
            stream_interval_ms: files.streaming.interval_ms,
            stream_min_entries: files.streaming.min_entries,
            content_probing: files.enrichment.content_probing,
            probe_budget: files.probe_budget,
            enrich_max_concurrent_batches: files.enrichment.max_concurrent_batches,
            enrich_batch_size: files.enrichment.batch_size,
            child_count_limit: files.enrichment.child_count_limit,
            enrich_priority_limit: files.enrichment.priority_limit,
            enrich_coalesce_ms: files.enrichment.coalesce_ms,
            enrich_reorder_coalesce_ms: files.enrichment.reorder_coalesce_ms,
            enrich_coalesce_max_updates: files.enrichment.coalesce_max_updates,
            preview_workers: files.preview.workers,
            preview_cache_entries: files.preview.cache_entries,
            preview_cache_mib: files.preview.cache_mib,
            max_thumbnail_source_mib: files.preview.max_thumbnail_source_mib,
            external_thumbnail_timeout_secs: files.preview.external_thumbnail_timeout_secs,
            watch_debounce_ms: files.watching.debounce_ms,
            watch_incremental_limit: files.watching.incremental_limit,
            local_copy_buffer_kib: files.transfer.local_buffer_kib,
            remote_transfer_buffer_kib: files.transfer.remote_buffer_kib,
        }
    }
}

impl Default for PerformanceForm {
    fn default() -> Self {
        Self::from(&FilesPreferences::default())
    }
}

impl PerformanceForm {
    #[cfg(test)]
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(in crate::widgets::settings::ui) fn apply_to(&self, files: &mut FilesPreferences) -> bool {
        if *self == Self::from(&*files) {
            return false;
        }
        files.streaming.initial_delay_ms = self.stream_initial_delay_ms;
        files.streaming.interval_ms = self.stream_interval_ms;
        files.streaming.min_entries = self.stream_min_entries;
        files.enrichment.content_probing = self.content_probing;
        files.probe_budget = self.probe_budget;
        files.enrichment.max_concurrent_batches = self.enrich_max_concurrent_batches;
        files.enrichment.batch_size = self.enrich_batch_size;
        files.enrichment.child_count_limit = self.child_count_limit;
        files.enrichment.priority_limit = self.enrich_priority_limit;
        files.enrichment.coalesce_ms = self.enrich_coalesce_ms;
        files.enrichment.reorder_coalesce_ms = self.enrich_reorder_coalesce_ms;
        files.enrichment.coalesce_max_updates = self.enrich_coalesce_max_updates;
        files.preview.workers = self.preview_workers;
        files.preview.cache_entries = self.preview_cache_entries;
        files.preview.cache_mib = self.preview_cache_mib;
        files.preview.max_thumbnail_source_mib = self.max_thumbnail_source_mib;
        files.preview.external_thumbnail_timeout_secs = self.external_thumbnail_timeout_secs;
        files.watching.debounce_ms = self.watch_debounce_ms;
        files.watching.incremental_limit = self.watch_incremental_limit;
        files.transfer.local_buffer_kib = self.local_copy_buffer_kib;
        files.transfer.remote_buffer_kib = self.remote_transfer_buffer_kib;
        true
    }
}

struct NumericSpec {
    label: &'static str,
    help: &'static str,
    range: NumberRange,
    unit: &'static str,
    get: fn(&FilesPreferences) -> f64,
    set: fn(&mut FilesPreferences, f64),
}

const fn num(
    label: &'static str,
    help: &'static str,
    (min, max, step): (f32, f32, f32),
    unit: &'static str,
    get: fn(&FilesPreferences) -> f64,
    set: fn(&mut FilesPreferences, f64),
) -> NumericSpec {
    NumericSpec {
        label,
        help,
        range: NumberRange { min, max, step },
        unit,
        get,
        set,
    }
}

const STREAMING_SPECS: &[NumericSpec] = &[
    num(
        "files-advanced-stream-delay",
        "files-advanced-stream-delay-help",
        (25.0, 1000.0, 25.0),
        " ms",
        |f| f.streaming.initial_delay_ms as f64,
        |f, v| f.streaming.initial_delay_ms = v.round() as u64,
    ),
    num(
        "files-advanced-stream-interval",
        "files-advanced-stream-interval-help",
        (50.0, 2000.0, 50.0),
        " ms",
        |f| f.streaming.interval_ms as f64,
        |f, v| f.streaming.interval_ms = v.round() as u64,
    ),
    num(
        "files-advanced-stream-min-entries",
        "files-advanced-stream-min-entries-help",
        (0.0, 2000.0, 50.0),
        "",
        |f| f.streaming.min_entries as f64,
        |f, v| f.streaming.min_entries = v.round() as usize,
    ),
];

const ENRICHMENT_SPECS: &[NumericSpec] = &[
    num(
        "probe-budget",
        "probe-budget-help",
        (0.0, 2048.0, 32.0),
        "",
        |f| f.probe_budget as f64,
        |f, v| f.probe_budget = v.round() as usize,
    ),
    num(
        "files-advanced-enrich-concurrency",
        "files-advanced-enrich-concurrency-help",
        (1.0, 16.0, 1.0),
        "",
        |f| f.enrichment.max_concurrent_batches as f64,
        |f, v| f.enrichment.max_concurrent_batches = v.round() as usize,
    ),
    num(
        "files-advanced-enrich-batch-size",
        "files-advanced-enrich-batch-size-help",
        (8.0, 256.0, 8.0),
        "",
        |f| f.enrichment.batch_size as f64,
        |f, v| f.enrichment.batch_size = v.round() as usize,
    ),
    num(
        "files-advanced-child-count-limit",
        "files-advanced-child-count-limit-help",
        (100.0, 10000.0, 100.0),
        "",
        |f| f64::from(f.enrichment.child_count_limit),
        |f, v| f.enrichment.child_count_limit = v.round() as u32,
    ),
    num(
        "files-advanced-enrich-priority-limit",
        "files-advanced-enrich-priority-limit-help",
        (32.0, 1024.0, 32.0),
        "",
        |f| f.enrichment.priority_limit as f64,
        |f, v| f.enrichment.priority_limit = v.round() as usize,
    ),
    num(
        "files-advanced-enrich-coalesce",
        "files-advanced-enrich-coalesce-help",
        (8.0, 250.0, 8.0),
        " ms",
        |f| f.enrichment.coalesce_ms as f64,
        |f, v| f.enrichment.coalesce_ms = v.round() as u64,
    ),
    num(
        "files-advanced-enrich-reorder-coalesce",
        "files-advanced-enrich-reorder-coalesce-help",
        (30.0, 1000.0, 10.0),
        " ms",
        |f| f.enrichment.reorder_coalesce_ms as f64,
        |f, v| f.enrichment.reorder_coalesce_ms = v.round() as u64,
    ),
    num(
        "files-advanced-enrich-max-updates",
        "files-advanced-enrich-max-updates-help",
        (64.0, 4096.0, 64.0),
        "",
        |f| f.enrichment.coalesce_max_updates as f64,
        |f, v| f.enrichment.coalesce_max_updates = v.round() as usize,
    ),
];

const PREVIEW_SPECS: &[NumericSpec] = &[
    num(
        "files-advanced-preview-workers",
        "files-advanced-preview-workers-help",
        (1.0, 8.0, 1.0),
        "",
        |f| f.preview.workers as f64,
        |f, v| f.preview.workers = v.round() as usize,
    ),
    num(
        "files-advanced-preview-cache-entries",
        "files-advanced-preview-cache-entries-help",
        (32.0, 2048.0, 32.0),
        "",
        |f| f.preview.cache_entries as f64,
        |f, v| f.preview.cache_entries = v.round() as usize,
    ),
    num(
        "files-advanced-preview-cache-mib",
        "files-advanced-preview-cache-mib-help",
        (16.0, 1024.0, 16.0),
        " MiB",
        |f| f.preview.cache_mib as f64,
        |f, v| f.preview.cache_mib = v.round() as usize,
    ),
    num(
        "files-advanced-thumbnail-source-mib",
        "files-advanced-thumbnail-source-mib-help",
        (4.0, 256.0, 4.0),
        " MiB",
        |f| f.preview.max_thumbnail_source_mib as f64,
        |f, v| f.preview.max_thumbnail_source_mib = v.round() as u64,
    ),
    num(
        "files-advanced-external-thumbnail-timeout",
        "files-advanced-external-thumbnail-timeout-help",
        (2.0, 60.0, 2.0),
        " s",
        |f| f.preview.external_thumbnail_timeout_secs as f64,
        |f, v| f.preview.external_thumbnail_timeout_secs = v.round() as u64,
    ),
];

const IO_SPECS: &[NumericSpec] = &[
    num(
        "files-advanced-watch-debounce",
        "files-advanced-watch-debounce-help",
        (25.0, 1000.0, 25.0),
        " ms",
        |f| f.watching.debounce_ms as f64,
        |f, v| f.watching.debounce_ms = v.round() as u64,
    ),
    num(
        "files-advanced-watch-limit",
        "files-advanced-watch-limit-help",
        (32.0, 2048.0, 32.0),
        "",
        |f| f.watching.incremental_limit as f64,
        |f, v| f.watching.incremental_limit = v.round() as usize,
    ),
    num(
        "files-advanced-local-buffer",
        "files-advanced-local-buffer-help",
        (16.0, TransferPreferences::MAX_BUFFER_KIB as f32, 16.0),
        " KiB",
        |f| f.transfer.local_buffer_kib as f64,
        |f, v| f.transfer.local_buffer_kib = v.round() as usize,
    ),
    num(
        "files-advanced-remote-buffer",
        "files-advanced-remote-buffer-help",
        (16.0, TransferPreferences::MAX_BUFFER_KIB as f32, 16.0),
        " KiB",
        |f| f.transfer.remote_buffer_kib as f64,
        |f, v| f.transfer.remote_buffer_kib = v.round() as usize,
    ),
];

impl super::super::View {
    pub(in crate::widgets::settings::ui) fn performance(&self) -> AnyView {
        install_stylesheet(PERFORMANCE_SHEET, PERFORMANCE_CSS);
        let unlocked = self.performance_unlocked;
        let reset = self.clone();
        let focus = self.page_focus;
        let preferences = self.preferences;
        let disabled = Signal::derive_local(move || !unlocked.get());
        let defaults = FilesPreferences::default();

        let render_numeric_rows = |specs: &[NumericSpec]| -> Vec<AnyView> {
            specs
                .iter()
                .map(|spec| {
                    let get = spec.get;
                    let set = spec.set;
                    let range = spec.range;
                    let view = self.clone();
                    let binding = Binding::controlled(
                        Signal::derive_local(move || {
                            f64::from(range.quantize(preferences.with(|p| get(&p.files)) as f32))
                        }),
                        move |v: f64| {
                            if unlocked.get_untracked() {
                                let clamped = f64::from(range.quantize(v as f32));
                                view.apply(|p| set(&mut p.files, clamped));
                            }
                        },
                    );
                    settings::number_setting_disabled(
                        spec.label,
                        Some(spec.help),
                        binding,
                        range,
                        spec.unit,
                        get(&defaults),
                        disabled,
                        focus,
                    )
                })
                .collect()
        };

        let render_section = |group: &'static str, rows: Vec<AnyView>| -> AnyView {
            AnyView::new(view! {
                column(class = "gds-setting-section") {
                    text(class = "gds-setting-group") {{move || i18n::text(group)}}
                    {rows}
                }
            })
        };

        let content_probing_view = self.clone();
        let content_probing_binding = Binding::controlled(
            Signal::derive_local(move || preferences.with(|p| p.files.enrichment.content_probing)),
            move |v: bool| {
                if unlocked.get_untracked() {
                    content_probing_view.apply(|p| p.files.enrichment.content_probing = v);
                }
            },
        );
        let mut enrichment_rows = vec![settings::toggle_setting_disabled(
            "files-advanced-content-probing",
            Some("files-advanced-content-probing-help"),
            content_probing_binding,
            defaults.enrichment.content_probing,
            disabled,
            focus,
        )];
        enrichment_rows.extend(render_numeric_rows(ENRICHMENT_SPECS));

        let form_view = view! {
            column(
                class = "gds-setting-form",
                attr:data-disabled = move || disabled.get().then(|| "true".to_owned()),
            ) {
                {render_section("files-advanced-group-streaming", render_numeric_rows(STREAMING_SPECS))}
                {render_section("files-advanced-group-enrichment", enrichment_rows)}
                {render_section("files-advanced-group-preview", render_numeric_rows(PREVIEW_SPECS))}
                {render_section("files-advanced-group-io", render_numeric_rows(IO_SPECS))}
            }
        };

        AnyView::new(view! {
            column(class = "gds-settings-perf", attr:data-testid = "settings-performance-page") {
                row(
                    class = "gds-settings-perf__banner",
                    attr:data-locked = move || (!unlocked.get()).then(|| "true".to_owned()),
                    attr:data-testid = "settings-performance-notice",
                ) {
                    box(class = "gds-settings-perf__icon") {
                        {move || {
                            let name = if unlocked.get() {
                                IconName::Info
                            } else {
                                IconName::TriangleAlert
                            };
                            view! { Icon(name = name, size = 16.0) }.into_view()
                        }}
                    }
                    column(class = "gds-settings-perf__text") {
                        text(class = "gds-settings-perf__title") {{move || i18n::text("settings-performance-notice-title")}}
                        text(class = "gds-settings-perf__desc") {{move || i18n::text("settings-performance-notice")}}
                    }
                    box(class = "gds-settings-perf__action") {
                        {move || {
                            let reset_view = reset.clone();
                            if unlocked.get() {
                                let modified = preferences.with(|p| {
                                    PerformanceForm::from(&p.files) != PerformanceForm::default()
                                });
                                AnyView::new(view! {
                                    SettingReset {
                                        {modified.then(|| view! {
                                            IconButton(
                                                icon = IconName::RotateCcw,
                                                label = Signal::derive_local(|| i18n::text("form-reset")),
                                                attr:data-testid = "settings-performance-reset",
                                                on:click = move |_| {
                                                    reset_view.apply(|p| {
                                                        PerformanceForm::default().apply_to(&mut p.files);
                                                    });
                                                    focus.focus();
                                                },
                                            )
                                        }.into_view())}
                                    }
                                })
                            } else {
                                AnyView::new(view! {
                                    Button(
                                        variant = ButtonVariant::Default,
                                        size = ButtonSize::Sm,
                                        attr:data-testid = "settings-performance-unlock",
                                        on:click = move |_| {
                                            unlocked.set(true);
                                            focus.focus();
                                        },
                                    ) {{move || i18n::text("settings-performance-unlock")}}
                                })
                            }
                        }}
                    }
                }
                {form_view}
            }
        })
    }
}

#[cfg(test)]
mod tests;
