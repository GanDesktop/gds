//! Domain models, timing/sandbox configuration, owned context snapshots, and resolved menu nodes
//! for GDS Files JavaScript plugins.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::{
    i18n::LocalizedText,
    service::context_actions::{
        Capabilities, EntryKindFilter, IconSpec, Placement, Predicate, SelectionContext,
        TargetItem, TargetSurface,
    },
};

/// Supported JS plugin export `apiVersion`.
pub const PLUGIN_API_VERSION: u32 = 1;

/// Maximum source size for a single `.js`/`.mjs` module file (512 KiB).
pub const MAX_PLUGIN_MODULE_BYTES: u64 = 512 * 1024;

/// Maximum number of plugins loaded across all search directories.
pub const MAX_LOADED_PLUGINS: usize = 64;

/// Default memory cap per QuickJS runtime (16 MiB).
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// Default QuickJS call stack limit (512 KiB).
pub const DEFAULT_MAX_STACK_BYTES: usize = 512 * 1024;

/// Default right-click grace window before displaying static items and patching dynamic items in.
pub const DEFAULT_RESOLVE_GRACE_MS: u64 = 16;

/// Default per-plugin hard timeout for right-click `when()` / `resolve()` hooks.
pub const DEFAULT_RESOLVE_TIMEOUT_MS: u64 = 300;

/// Load-time evaluation timeout for compiling and inspecting a plugin module.
pub const PLUGIN_LOAD_TIMEOUT: Duration = Duration::from_secs(2);

/// Runtime timing and sandbox configuration (tunable via environment variables for debugging).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginRuntimeConfig {
    /// Short grace window on menu open before falling back to async reactive patching.
    pub grace_window: Duration,
    /// Hard wall-clock timeout per plugin during right-click probing (`when()` / `resolve()`).
    pub resolve_timeout: Duration,
    /// Per-runtime QuickJS heap ceiling (bytes).
    pub memory_limit_bytes: usize,
    /// Per-runtime QuickJS stack ceiling (bytes).
    pub max_stack_bytes: usize,
}

impl Default for PluginRuntimeConfig {
    fn default() -> Self {
        Self {
            grace_window: Duration::from_millis(DEFAULT_RESOLVE_GRACE_MS),
            resolve_timeout: Duration::from_millis(DEFAULT_RESOLVE_TIMEOUT_MS),
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            max_stack_bytes: DEFAULT_MAX_STACK_BYTES,
        }
    }
}

impl PluginRuntimeConfig {
    /// Load defaults with optional debug overrides from:
    /// - `GDS_FILES_PLUGIN_GRACE_MS`
    /// - `GDS_FILES_PLUGIN_RESOLVE_TIMEOUT_MS`
    /// - `GDS_FILES_PLUGIN_MEMORY_MIB`
    #[must_use]
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(raw) = std::env::var("GDS_FILES_PLUGIN_GRACE_MS")
            && let Ok(ms) = raw.trim().parse::<u64>()
        {
            cfg.grace_window = Duration::from_millis(ms.min(500));
        }
        if let Ok(raw) = std::env::var("GDS_FILES_PLUGIN_RESOLVE_TIMEOUT_MS")
            && let Ok(ms) = raw.trim().parse::<u64>()
        {
            cfg.resolve_timeout = Duration::from_millis(ms.clamp(20, 10_000));
        }
        if let Ok(raw) = std::env::var("GDS_FILES_PLUGIN_MEMORY_MIB")
            && let Ok(mib) = raw.trim().parse::<usize>()
        {
            cfg.memory_limit_bytes = mib.clamp(4, 256) * 1024 * 1024;
        }
        cfg
    }
}

/// Diagnostic emitted when a JS plugin file or manifest fails validation or loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

/// Owned snapshot of one selected item passed to JS plugins (`ctx.items[i]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginTargetItem {
    pub path: Option<PathBuf>,
    pub uri: String,
    pub scheme: String,
    pub file_name: OsString,
    pub parent_dir: Option<PathBuf>,
    pub kind: EntryKindFilter,
    pub mime: String,
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    pub capabilities: Capabilities,
}

impl PluginTargetItem {
    pub(crate) fn as_target_item(&self) -> TargetItem<'_> {
        TargetItem {
            path: self.path.as_deref(),
            uri: &self.uri,
            scheme: &self.scheme,
            file_name: self.file_name.as_os_str(),
            parent_dir: self.parent_dir.as_deref(),
            kind: self.kind,
            mime: &self.mime,
            capabilities: self.capabilities,
        }
    }
}

/// Owned right-click context snapshot passed to both JS `when`/`resolve` and `run`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginContext {
    pub surface: TargetSurface,
    pub current_dir: Option<PathBuf>,
    pub current_dir_uri: Option<String>,
    pub current_dir_scheme: String,
    pub current_dir_capabilities: Capabilities,
    pub home_dir: Option<PathBuf>,
    pub locale: String,
    pub locales: Vec<String>,
    pub items: Vec<PluginTargetItem>,
}

impl PluginContext {
    pub(crate) fn borrow_items(&self) -> Vec<TargetItem<'_>> {
        self.items
            .iter()
            .map(PluginTargetItem::as_target_item)
            .collect()
    }

    pub(crate) fn as_selection<'a>(&'a self, items: &'a [TargetItem<'a>]) -> SelectionContext<'a> {
        SelectionContext {
            surface: self.surface,
            current_dir: self.current_dir.as_deref(),
            current_dir_uri: self.current_dir_uri.as_deref(),
            current_dir_scheme: &self.current_dir_scheme,
            current_dir_capabilities: self.current_dir_capabilities,
            items,
            locales: &self.locales,
        }
    }
}

/// Static submenu declaration exported by a JS plugin (`menus: [...]`).
#[derive(Clone, Debug)]
pub struct PluginMenuSpec {
    pub id: String,
    pub label: LocalizedText,
    pub icon: Option<IconSpec>,
    pub parent: Option<String>,
    pub placement: Placement,
    pub order: i32,
}

/// How an action or provider filters visibility.
#[derive(Clone, Debug)]
pub(crate) enum WhenSpec {
    /// Declarative `WhenPredicate` evaluated in Rust with zero JS calls.
    Static(Predicate),
    /// JavaScript `when(ctx, probe)` function (sync or async).
    DynamicFn,
}

/// Metadata extracted at load time for one static/semi-dynamic `actions[index]` entry.
#[derive(Clone, Debug)]
pub(crate) struct PluginActionMeta {
    pub index: usize,
    pub id: String,
    pub submenu: Option<String>,
    pub placement: Placement,
    pub order: i32,
    pub destructive: bool,
    pub when: WhenSpec,
    /// Present when `label` is a static `LocalizedText`; `None` when it is a JS function.
    pub static_label: Option<LocalizedText>,
    /// Present when `tooltip` is static (`Some(None)` means omitted; `None` means JS function).
    pub static_tooltip: Option<Option<LocalizedText>>,
    /// Present when `icon` is static (`Some(None)` means omitted; `None` means JS function).
    pub static_icon: Option<Option<IconSpec>>,
    /// Present when `disabled` is static (`None` means JS function).
    pub static_disabled: Option<bool>,
    pub has_resolve: bool,
}

impl PluginActionMeta {
    /// True when this action can be projected purely in Rust with zero JS execution on right-click.
    #[must_use]
    pub(crate) fn is_pure_static(&self) -> bool {
        matches!(self.when, WhenSpec::Static(_))
            && self.static_label.is_some()
            && self.static_tooltip.is_some()
            && self.static_icon.is_some()
            && self.static_disabled.is_some()
            && !self.has_resolve
    }
}

/// Metadata extracted at load time for one `providers[index]` entry.
#[derive(Clone, Debug)]
pub(crate) struct PluginProviderMeta {
    pub index: usize,
    pub id: String,
    pub submenu: Option<String>,
    pub placement: Placement,
    pub order: i32,
    pub when: WhenSpec,
}

/// Handle identifying which JS callback to invoke when the user clicks a resolved menu item.
#[derive(Clone)]
pub enum PluginActionHandle {
    /// Static `actions[action_index].run(ctx, api)` launched in a fresh isolated runtime.
    StaticAction {
        plugin: Arc<super::runtime::LoadedPlugin>,
        action_index: usize,
        action_id: String,
    },
    /// Dynamic item returned by a `provider.resolve()` whose JS closure lives inside `session`.
    DynamicItem {
        plugin: Arc<super::runtime::LoadedPlugin>,
        session: Arc<super::runtime::ProbeSession>,
        callback_token: u64,
        item_id: String,
    },
}

impl std::fmt::Debug for PluginActionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StaticAction {
                plugin, action_id, ..
            } => f
                .debug_struct("StaticAction")
                .field("plugin", &plugin.id)
                .field("action_id", action_id)
                .finish(),
            Self::DynamicItem {
                plugin,
                callback_token,
                item_id,
                ..
            } => f
                .debug_struct("DynamicItem")
                .field("plugin", &plugin.id)
                .field("callback_token", callback_token)
                .field("item_id", item_id)
                .finish(),
        }
    }
}

impl PluginActionHandle {
    /// Stable identifier of the owning plugin (used for logging and task diagnostics).
    #[must_use]
    pub fn plugin_id(&self) -> &str {
        match self {
            Self::StaticAction { plugin, .. } | Self::DynamicItem { plugin, .. } => &plugin.id,
        }
    }
}

/// Resolved menu entry produced by JS plugins ready to project into `zgui` `MenuEntry` items.
#[derive(Clone, Debug)]
pub enum ResolvedPluginNode {
    Item {
        id: String,
        label: String,
        tooltip: Option<String>,
        icon: Option<IconSpec>,
        disabled: bool,
        destructive: bool,
        order: i32,
        handle: PluginActionHandle,
    },
    Submenu {
        id: String,
        label: String,
        icon: Option<IconSpec>,
        order: i32,
        children: Vec<ResolvedPluginNode>,
    },
    Separator,
}

impl ResolvedPluginNode {
    pub(crate) fn sort_key(&self) -> (i32, String, &str) {
        match self {
            Self::Item {
                id, label, order, ..
            }
            | Self::Submenu {
                id, label, order, ..
            } => (*order, label.to_lowercase(), id.as_str()),
            Self::Separator => (i32::MAX, String::new(), ""),
        }
    }
}

/// Partitioned resolved JS plugin entries matching [`MatchedMenu`] buckets.
#[derive(Clone, Debug, Default)]
pub struct ResolvedPluginMenu {
    pub top_level: Vec<ResolvedPluginNode>,
    pub actions_submenu: Vec<ResolvedPluginNode>,
    /// Non-fatal runtime errors or timeouts observed while evaluating dynamic `when`/`resolve`
    /// hooks so the host UI can surface actionable warnings instead of hiding items silently.
    pub errors: Vec<String>,
}

impl ResolvedPluginMenu {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.top_level.is_empty() && self.actions_submenu.is_empty()
    }

    pub fn merge(&mut self, other: Self) {
        self.top_level.extend(other.top_level);
        self.actions_submenu.extend(other.actions_submenu);
        self.errors.extend(other.errors);
    }

    /// Sort menu entries by `(order, lowercase label, id)` while preserving explicit separators.
    pub fn sort_by_order(&mut self) {
        sort_node_runs(&mut self.top_level);
        sort_node_runs(&mut self.actions_submenu);
    }
}

fn sort_node_runs(nodes: &mut [ResolvedPluginNode]) {
    for slice in nodes.split_mut(|node| matches!(node, ResolvedPluginNode::Separator)) {
        slice.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    }
}

/// Validate a declarative `RawWhen` object into a zero-I/O [`Predicate`].
pub(crate) fn compile_raw_when(
    owner_label: &str,
    raw: crate::service::context_actions::model::RawWhen,
    try_exec_cache: &mut std::collections::HashMap<String, bool>,
) -> Result<Option<Predicate>, String> {
    use crate::service::{
        context_actions::model::{
            PatternList, compile_glob_filter, parse_capabilities, parse_pattern_list,
            parse_selection,
        },
        desktop::entry::try_exec_available,
    };

    let selection = parse_selection(raw.selection, raw.surface)
        .map_err(|detail| format!("{owner_label}: {detail}"))?;

    let schemes = match raw.schemes {
        Some(list) => parse_pattern_list(list, false),
        None => PatternList {
            include: vec!["file".to_owned()],
            exclude: Vec::new(),
        },
    };
    let mime_types = parse_pattern_list(raw.mime_types, false);
    let extensions = parse_pattern_list(raw.extensions, true);
    let case_sensitive = raw.case_sensitive.unwrap_or(true);
    let basenames = compile_glob_filter(&raw.basenames, case_sensitive, false)
        .map_err(|detail| format!("{owner_label} basenames: {detail}"))?;
    let folders = compile_glob_filter(&raw.folders, true, true)
        .map_err(|detail| format!("{owner_label} folders: {detail}"))?;
    let capabilities = parse_capabilities(&raw.capabilities)
        .map_err(|detail| format!("{owner_label}: {detail}"))?;

    for program in raw.try_exec {
        let trimmed = program.trim();
        if trimmed.is_empty() {
            continue;
        }
        let available = *try_exec_cache
            .entry(trimmed.to_owned())
            .or_insert_with(|| try_exec_available(trimmed));
        if !available {
            return Ok(None);
        }
    }

    Ok(Some(Predicate {
        surface: raw.surface,
        selection,
        schemes,
        kinds: raw.kinds,
        mime_types,
        extensions,
        basenames,
        folders,
        capabilities,
    }))
}

/// Default `when` predicate when an action omits `when` completely (local selection, `>= 1` item).
pub(crate) fn default_action_predicate() -> Predicate {
    use crate::service::context_actions::{
        CountRule,
        model::{GlobFilter, PatternList},
    };
    Predicate {
        surface: TargetSurface::Selection,
        selection: CountRule::Range { min: 1, max: None },
        schemes: PatternList {
            include: vec!["file".to_owned()],
            exclude: Vec::new(),
        },
        kinds: Vec::new(),
        mime_types: PatternList::default(),
        extensions: PatternList::default(),
        basenames: GlobFilter::default(),
        folders: GlobFilter::default(),
        capabilities: Vec::new(),
    }
}

/// Compute a clean plugin fallback ID from a file or directory path.
pub(crate) fn fallback_plugin_id(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("plugin")
        .to_owned()
}
