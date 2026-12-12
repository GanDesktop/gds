//! Embedded QuickJS-NG (`rquickjs`) plugin engine for GDS Files.
//!
//! Provides hot-reloading single-file (`*.js`/`*.mjs`) and directory (`<dir>/index.js`) ESM
//! plugins with static declarative `when` predicates, synchronous or asynchronous JS `when(ctx,
//! probe)` functions, dynamic `providers`, sandboxed memory/stack/timeout limits, and a clean
//! UI-independent [`PluginHost`] trait.

mod bindings;
mod host;
mod loader;
mod model;
mod registry;
mod runtime;
#[cfg(test)]
mod tests;

/// Bundled TypeScript declaration file (`gds-files.d.ts`) matching `apiVersion: 1`.
pub const PLUGIN_TYPES_DTS: &str = include_str!("plugins_js/types/gds-files.d.ts");

pub use host::{
    ConfirmRequest, HostFuture, NotifyLevel, PluginHost, PromptRequest, TerminalRequest,
};
pub use loader::{PluginSearchDirs, resolve_files_plugin_dirs};
pub use model::{
    DEFAULT_MAX_STACK_BYTES, DEFAULT_MEMORY_LIMIT_BYTES, DEFAULT_RESOLVE_GRACE_MS,
    DEFAULT_RESOLVE_TIMEOUT_MS, MAX_LOADED_PLUGINS, MAX_PLUGIN_MODULE_BYTES, PLUGIN_API_VERSION,
    PluginActionHandle, PluginContext, PluginDiagnostic, PluginMenuSpec, PluginRuntimeConfig,
    PluginTargetItem, ResolvedPluginMenu, ResolvedPluginNode,
};
pub use registry::{PluginCatalog, PluginCatalogUpdate, PluginRegistry, load_plugins_from_dirs};
pub use runtime::{LoadedPlugin, ProbeSession, execute_plugin_action};
