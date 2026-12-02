//! Explicit file-layout relationships exposed to other entity slices.
pub(crate) mod location {
    pub(crate) use super::super::ViewMode;
    pub(crate) use super::super::columns::Layout;
    #[cfg(test)]
    pub(crate) use super::super::directory::{ChildCount, read_directory, read_directory_base_in};
    pub(crate) use super::super::directory::{
        DirectorySnapshot, Entry as DirectoryEntry, EntryWarning, Error as DirectoryError,
        MimeGeneration, ReadOptions, StreamOptions, read_directory_base_streaming_in,
    };
    pub(crate) use super::super::sorting::Sort;
    pub(crate) use super::super::ui::{DirectoryIcons, FileIcon};
}

pub(crate) mod preferences {
    pub(crate) use super::super::directory::{
        DEFAULT_BATCH_SIZE, DEFAULT_CHILD_COUNT_LIMIT, DEFAULT_COALESCE_MAX_UPDATES,
        DEFAULT_COALESCE_MS, DEFAULT_MAX_CONCURRENT_BATCHES, DEFAULT_PRIORITY_LIMIT,
        DEFAULT_PROBE_BUDGET, DEFAULT_REORDER_COALESCE_MS, DEFAULT_STREAM_INITIAL_DELAY_MS,
        DEFAULT_STREAM_INTERVAL_MS, DEFAULT_STREAM_MIN_ENTRIES, DEFAULT_WATCH_DEBOUNCE_MS,
        DEFAULT_WATCH_INCREMENTAL_LIMIT, StreamOptions,
    };
}
