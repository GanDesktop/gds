//! Native TOML context-menu action manifests and drop-in `scripts/` discovery, zero-I/O
//! matching, lossless `OsString` argument expansion, background process-group execution, and
//! live filesystem hot-reloading.

mod expand;
mod loader;
mod matcher;
mod model;
mod registry;
mod runner;
#[cfg(test)]
mod tests;

pub use expand::{ExpandError, ExpandedBatch, ExpandedCommand, expand_action};
pub use loader::{
    Catalog, ConfigDiagnostic, SearchDirs, load_from_dirs, resolve_files_search_dirs,
};
pub use matcher::{MatchedMenu, MatchedNode, SelectionContext, TargetItem, match_catalog};
pub use model::{
    ActionSource, ActionSpec, BackgroundNotify, Capabilities, Capability, CapabilityRule,
    CloseOnExit, CommandSpec, CountRule, CwdPolicy, EntryKindFilter, ExecutionMode, IconSpec,
    LocalizedText, MenuSpec, Placement, Predicate, RunSpec, TargetSurface,
};
pub use registry::{CatalogUpdate, Registry};
pub use runner::{BackgroundError, BackgroundOutcome, run_background_command};

/// Build the ordered FreeDesktop locale preference chain (`lang_COUNTRY@MODIFIER`, `lang_COUNTRY`,
/// `lang@MODIFIER`, `lang`) starting from `preferred` (when provided) and falling back to POSIX
/// environment variables (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
#[must_use]
pub fn resolve_locales(preferred: Option<&str>) -> Vec<String> {
    crate::service::desktop::entry::preferred_locales(preferred)
}
