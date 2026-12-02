//! Sibling directory image catalog ordered naturally.

mod api;
mod model;

pub use api::{scan_folder, scan_siblings};
pub use model::{CatalogEntryMeta, CatalogState};
