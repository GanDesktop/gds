//! Sibling directory image catalog with sortable order and live filesystem watching.

mod api;
mod model;
mod watch;

pub use api::{inspect_entry, scan_folder_with_sort, scan_siblings_with_sort};
pub use model::{CatalogEntry, CatalogEntryMeta, CatalogState};
pub use watch::{WatchBatch, spawn_directory_watcher};
