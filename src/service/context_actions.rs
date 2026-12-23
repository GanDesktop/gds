//! Shared context-menu predicate engine, drop-in `scripts/` discovery & live hot-reloading,
//! and supervised background process-group execution.

pub(crate) mod loader;
pub(crate) mod matcher;
pub(crate) mod model;
pub(crate) mod registry;
mod runner;
#[cfg(test)]
mod tests;

pub use loader::{
    MAX_SCRIPT_DEPTH, MAX_SCRIPTS, ScriptCatalog, ScriptDiagnostic, ScriptDirs, ScriptNode,
    load_scripts_from_dirs, resolve_files_script_dirs,
};
pub use matcher::{SelectionContext, TargetItem, matches_predicate};
pub use model::{
    Capabilities, Capability, CapabilityRule, CloseOnExit, CountRule, EntryKindFilter, IconSpec,
    Placement, Predicate, TargetSurface,
};
pub use registry::{ScriptsRegistry, ScriptsUpdate};
pub use runner::{
    BackgroundCommand, BackgroundError, BackgroundOutcome, ScriptCommandError,
    build_script_command, run_background_command,
};

/// Build the ordered FreeDesktop locale preference chain (`lang_COUNTRY@MODIFIER`, `lang_COUNTRY`,
/// `lang@MODIFIER`, `lang`) starting from `preferred` (when provided) and falling back to POSIX
/// environment variables (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
#[must_use]
pub fn resolve_locales(preferred: Option<&str>) -> Vec<String> {
    crate::service::desktop::entry::preferred_locales(preferred)
}
