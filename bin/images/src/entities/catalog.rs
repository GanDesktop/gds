//! Sibling directory image catalog sorted naturally by name with live filesystem watching.

mod api;
mod model;
mod watch;

pub use api::{inspect_entry, scan_folder, scan_siblings};
pub use model::{CatalogEntry, CatalogEntryMeta, CatalogState};
pub use watch::{WatchBatch, spawn_directory_watcher};
