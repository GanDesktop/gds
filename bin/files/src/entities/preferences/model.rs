//! Persisted Files preferences and their editor schema.

mod merge;

use gds::{
    appearance::{icon_theme, theme, typography},
    i18n::Language,
    ui::time,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesPreferences {
    pub show_hidden: bool,
    pub auto_focus_search: bool,
    #[serde(
        default = "default_probe_budget",
        skip_serializing_if = "is_default_probe_budget"
    )]
    pub probe_budget: usize,
    #[serde(default, skip_serializing_if = "StreamingPreferences::is_default")]
    pub streaming: StreamingPreferences,
    #[serde(default, skip_serializing_if = "EnrichmentPreferences::is_default")]
    pub enrichment: EnrichmentPreferences,
    #[serde(default, skip_serializing_if = "PreviewPreferences::is_default")]
    pub preview: PreviewPreferences,
    #[serde(default, skip_serializing_if = "WatchingPreferences::is_default")]
    pub watching: WatchingPreferences,
    #[serde(default, skip_serializing_if = "TransferPreferences::is_default")]
    pub transfer: TransferPreferences,
    pub sidebar: SidebarPreferences,
    /// Preferred content height above the terminal dock; shared by this window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_content_height: Option<f32>,
    /// Default browsing root, keyed by the volume's stable identity.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub volume_mount_points: std::collections::BTreeMap<String, std::path::PathBuf>,
}

fn default_probe_budget() -> usize {
    crate::entities::file::x::preferences::DEFAULT_PROBE_BUDGET
}

fn is_default_probe_budget(value: &usize) -> bool {
    *value == default_probe_budget()
}

impl Default for FilesPreferences {
    fn default() -> Self {
        Self {
            show_hidden: false,
            auto_focus_search: false,
            probe_budget: default_probe_budget(),
            streaming: StreamingPreferences::default(),
            enrichment: EnrichmentPreferences::default(),
            preview: PreviewPreferences::default(),
            watching: WatchingPreferences::default(),
            transfer: TransferPreferences::default(),
            sidebar: SidebarPreferences::default(),
            terminal_content_height: None,
            volume_mount_points: std::collections::BTreeMap::new(),
        }
    }
}

/// Configurable time and entry-count gates for progressive directory snapshots on slow storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamingPreferences {
    /// Elapsed milliseconds before emitting the first progressive snapshot.
    pub initial_delay_ms: u64,
    /// Minimum milliseconds between subsequent progressive snapshots during a slow scan.
    pub interval_ms: u64,
    /// Minimum collected entries before emitting progressive snapshots (`0` disables streaming).
    pub min_entries: usize,
}

impl Default for StreamingPreferences {
    fn default() -> Self {
        use crate::entities::file::x::preferences::{
            DEFAULT_STREAM_INITIAL_DELAY_MS, DEFAULT_STREAM_INTERVAL_MS, DEFAULT_STREAM_MIN_ENTRIES,
        };
        Self {
            initial_delay_ms: DEFAULT_STREAM_INITIAL_DELAY_MS,
            interval_ms: DEFAULT_STREAM_INTERVAL_MS,
            min_entries: DEFAULT_STREAM_MIN_ENTRIES,
        }
    }
}

impl StreamingPreferences {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn options(&self) -> crate::entities::file::x::preferences::StreamOptions {
        crate::entities::file::x::preferences::StreamOptions {
            initial_delay: std::time::Duration::from_millis(self.initial_delay_ms),
            interval: std::time::Duration::from_millis(self.interval_ms),
            min_entries: self.min_entries,
        }
    }
}

/// Configurable batch coalescing, concurrency, and priority-queue bounds for background enrichment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnrichmentPreferences {
    /// Whether background enrichment may read up to 8 KiB of ambiguous or unknown files.
    pub content_probing: bool,
    /// Maximum viewport-priority entries retained during rapid scrolling before shedding older rows.
    pub priority_limit: usize,
    /// Batch flush coalescing window (ms) when secondary metadata cannot alter row order.
    pub coalesce_ms: u64,
    /// Batch flush coalescing window (ms) when secondary metadata can alter order or filter membership.
    pub reorder_coalesce_ms: u64,
    /// Maximum pending updates buffered before forcing an immediate UI flush.
    pub coalesce_max_updates: usize,
    /// Maximum concurrent worker batches per directory enrichment pass.
    pub max_concurrent_batches: usize,
    /// Number of entries probed per background enrichment batch.
    pub batch_size: usize,
    /// Maximum direct children counted per folder before displaying a lower bound.
    pub child_count_limit: u32,
}

impl Default for EnrichmentPreferences {
    fn default() -> Self {
        use crate::entities::file::x::preferences::{
            DEFAULT_BATCH_SIZE, DEFAULT_CHILD_COUNT_LIMIT, DEFAULT_COALESCE_MAX_UPDATES,
            DEFAULT_COALESCE_MS, DEFAULT_MAX_CONCURRENT_BATCHES, DEFAULT_PRIORITY_LIMIT,
            DEFAULT_REORDER_COALESCE_MS,
        };
        Self {
            content_probing: true,
            priority_limit: DEFAULT_PRIORITY_LIMIT,
            coalesce_ms: DEFAULT_COALESCE_MS,
            reorder_coalesce_ms: DEFAULT_REORDER_COALESCE_MS,
            coalesce_max_updates: DEFAULT_COALESCE_MAX_UPDATES,
            max_concurrent_batches: DEFAULT_MAX_CONCURRENT_BATCHES,
            batch_size: DEFAULT_BATCH_SIZE,
            child_count_limit: DEFAULT_CHILD_COUNT_LIMIT,
        }
    }
}

impl EnrichmentPreferences {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Configurable worker concurrency, memory cache limits, and media decoding bounds for previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreviewPreferences {
    pub workers: usize,
    pub cache_entries: usize,
    pub cache_mib: usize,
    pub max_thumbnail_source_mib: u64,
    #[serde(alias = "video_thumbnail_timeout_secs")]
    pub external_thumbnail_timeout_secs: u64,
}

impl Default for PreviewPreferences {
    fn default() -> Self {
        Self {
            workers: gds::ui::file_inspection::DEFAULT_WORKERS,
            cache_entries: gds::ui::file_inspection::DEFAULT_CACHE_ENTRIES,
            cache_mib: gds::ui::file_inspection::DEFAULT_CACHE_MIB,
            max_thumbnail_source_mib:
                gds::service::file_inspection::DEFAULT_MAX_THUMBNAIL_SOURCE_MIB,
            external_thumbnail_timeout_secs:
                gds::service::file_inspection::DEFAULT_EXTERNAL_THUMBNAIL_TIMEOUT_SECS,
        }
    }
}

impl PreviewPreferences {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn cache_options(&self) -> gds::ui::file_inspection::Options {
        self.cache_options_with(None)
    }

    pub fn cache_options_with(
        &self,
        external_thumbnailers: Option<
            std::sync::Arc<gds::service::file_inspection::ExternalThumbnailers>,
        >,
    ) -> gds::ui::file_inspection::Options {
        gds::ui::file_inspection::Options {
            capacity: self.cache_entries.max(1),
            byte_budget: self.cache_mib.max(1).saturating_mul(1024 * 1024),
            workers: self.workers.max(1),
            inspection: gds::service::file_inspection::Options {
                max_thumbnail_source_bytes: self
                    .max_thumbnail_source_mib
                    .max(1)
                    .saturating_mul(1024 * 1024),
                external_thumbnail_timeout: std::time::Duration::from_secs(
                    self.external_thumbnail_timeout_secs.max(1),
                ),
                external_thumbnailers,
            },
        }
    }
}

/// Configurable filesystem watch coalescing and incremental reconciliation limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchingPreferences {
    pub debounce_ms: u64,
    pub incremental_limit: usize,
}

impl Default for WatchingPreferences {
    fn default() -> Self {
        use crate::entities::file::x::preferences::{
            DEFAULT_WATCH_DEBOUNCE_MS, DEFAULT_WATCH_INCREMENTAL_LIMIT,
        };
        Self {
            debounce_ms: DEFAULT_WATCH_DEBOUNCE_MS,
            incremental_limit: DEFAULT_WATCH_INCREMENTAL_LIMIT,
        }
    }
}

impl WatchingPreferences {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Configurable I/O buffer sizes for local and remote file transfers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferPreferences {
    pub local_buffer_kib: usize,
    pub remote_buffer_kib: usize,
}

impl Default for TransferPreferences {
    fn default() -> Self {
        Self {
            local_buffer_kib: Self::DEFAULT_LOCAL_BUFFER_KIB,
            remote_buffer_kib: Self::DEFAULT_REMOTE_BUFFER_KIB,
        }
    }
}

impl TransferPreferences {
    pub const DEFAULT_LOCAL_BUFFER_KIB: usize = 64;
    pub const DEFAULT_REMOTE_BUFFER_KIB: usize = 128;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn local_buffer_bytes(&self) -> usize {
        self.local_buffer_kib.saturating_mul(1024).max(4096)
    }

    pub fn remote_buffer_bytes(&self) -> usize {
        self.remote_buffer_kib.saturating_mul(1024).max(4096)
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarPreferences {
    #[serde(default = "default_true")]
    pub show_quick_access: bool,
    pub show_volumes: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tabs_height: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_access_height: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volumes_height: Option<f32>,
    pub quick_access_collapsed: bool,
    pub volumes_collapsed: bool,
    pub locations_collapsed: bool,
}

impl Default for SidebarPreferences {
    fn default() -> Self {
        Self {
            show_quick_access: true,
            show_volumes: false,
            tabs_height: None,
            quick_access_height: None,
            volumes_height: None,
            quick_access_collapsed: false,
            volumes_collapsed: false,
            locations_collapsed: false,
        }
    }
}

const fn default_thumbnailer_sandbox() -> bool {
    gds::service::file_inspection::ExternalThumbnailers::BWRAP_SUPPORTED
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, gds::ConfigEditor)]
#[serde(default)]
pub struct ThumbnailerCommands {
    #[setting(label = "thumbnailers-bwrap-command", help = "thumbnailers-bwrap-hint")]
    pub bwrap: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThumbnailerPreferences {
    pub enabled: bool,
    #[serde(default = "default_thumbnailer_sandbox")]
    pub use_bwrap: bool,
    #[serde(flatten)]
    pub commands: ThumbnailerCommands,
}

impl Default for ThumbnailerPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            use_bwrap: default_thumbnailer_sandbox(),
            commands: ThumbnailerCommands::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, gds::ConfigEditor)]
#[serde(default)]
pub struct Preferences {
    pub appearance: theme::Appearance,
    /// None enables interface animations while respecting system reduced motion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animations_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[setting(label = "form-language")]
    pub language: Option<Language>,
    /// How timestamps are displayed in this application.
    #[setting(label = "form-time-format")]
    pub time_format: time::Format,
    /// Font family and base text size for this application.
    #[serde(skip_serializing_if = "typography::Preferences::is_default")]
    pub font: typography::Preferences,
    /// Icon theme selection (`system`, built-in `lucide`, or installed custom theme ID).
    #[serde(default, skip_serializing_if = "icon_theme::Source::is_default")]
    pub icon_theme: icon_theme::Source,
    pub files: FilesPreferences,
    pub tags: crate::entities::tags::x::preferences::Preferences,
    pub thumbnailers: ThumbnailerPreferences,
    pub terminal: gds::ui::terminal::Preferences,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_enabled: Option<bool>,
}

impl Preferences {
    pub fn terminal_enabled(&self) -> bool {
        self.terminal_enabled.unwrap_or(true)
    }
}

#[cfg(test)]
mod tests;
