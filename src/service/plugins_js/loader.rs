//! Discovery of JS plugins across XDG config directories and a path-confined ESM module loader.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read as _},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use rquickjs::{
    Ctx, Error as JsError, Module, Result as JsResult,
    loader::{ImportAttributes, Loader, Resolver},
    module::Declared,
};

use crate::service::{
    context_actions::loader::{is_world_writable, merge_watch_targets},
    xdg,
};

use super::model::{MAX_LOADED_PLUGINS, MAX_PLUGIN_MODULE_BYTES, PluginDiagnostic};

/// Relative subdirectory under XDG config roots (`$XDG_CONFIG_HOME/gds/app/files/plugins`).
const FILES_PLUGINS_REL: &str = "gds/app/files/plugins";

/// Ordered search directories for JS plugins (highest priority first).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginSearchDirs {
    /// `(directory, user_owned)` pairs ordered from highest to lowest priority.
    pub plugin_dirs: Vec<(PathBuf, bool)>,
}

impl PluginSearchDirs {
    /// Directory targets to watch for live hot-reloading (missing directories are followed via
    /// their existing ancestors by [`crate::service::desktop::watch::Sources::set_directories`]).
    #[must_use]
    pub fn watch_targets(&self, extra_dirs: &[PathBuf]) -> Vec<PathBuf> {
        merge_watch_targets(&self.plugin_dirs, extra_dirs)
    }
}

/// Resolve the standard XDG plugin search directories for GDS Files.
#[must_use]
pub fn resolve_files_plugin_dirs() -> PluginSearchDirs {
    PluginSearchDirs {
        plugin_dirs: xdg::config_dirs_with_origin()
            .into_iter()
            .map(|(root, user_owned)| (root.join(FILES_PLUGINS_REL), user_owned))
            .collect(),
    }
}

/// One discovered plugin entry ready to compile and validate in QuickJS.
#[derive(Clone, Debug)]
pub(crate) struct DiscoveredPlugin {
    /// Canonical deduplication key (filename stem or directory name).
    pub key: String,
    /// Absolute path to the entry `.js`/`.mjs` file.
    pub entry_path: PathBuf,
    /// Canonical directory root for directory plugins (`None` for single-file plugins, which cannot
    /// import external sibling files).
    pub module_root: Option<PathBuf>,
    /// Normalized module name passed to QuickJS (`"index.js"` or `"<file>.js"`).
    pub entry_module_name: String,
    /// Entry source UTF-8 bytes read with size & permission checks.
    pub entry_source: String,
    pub user_owned: bool,
}

/// Discovery pass result across all XDG plugin directories.
#[derive(Debug, Default)]
pub(crate) struct DiscoveryResult {
    pub plugins: Vec<DiscoveredPlugin>,
    pub diagnostics: Vec<PluginDiagnostic>,
    /// Extra subdirectories (directory plugins) to watch for hot-reload.
    pub watch_dirs: Vec<PathBuf>,
}

/// Scan `dirs` for single-file (`*.js` / `*.mjs`) and directory (`<dir>/index.{js,mjs}`) plugins.
pub(crate) fn discover_plugins(dirs: &PluginSearchDirs) -> DiscoveryResult {
    let mut result = DiscoveryResult::default();
    let mut seen_keys = HashSet::new();

    for (dir, user_owned) in &dirs.plugin_dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = read_dir
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        entries.sort();

        for path in entries {
            if result.plugins.len() >= MAX_LOADED_PLUGINS {
                result.diagnostics.push(PluginDiagnostic {
                    path: dir.clone(),
                    message: format!("reached maximum plugin limit ({MAX_LOADED_PLUGINS})"),
                });
                return result;
            }
            let Some(name_os) = path.file_name() else {
                continue;
            };
            let Some(name) = name_os.to_str() else {
                continue;
            };
            if name.starts_with('.') || name.ends_with(".d.ts") {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };

            if meta.is_dir() {
                let Some(entry_path) = find_dir_entry(&path) else {
                    continue;
                };
                let key = name.to_owned();
                if !seen_keys.insert(key.clone()) {
                    continue;
                }
                if is_world_writable(&meta) {
                    result.diagnostics.push(PluginDiagnostic {
                        path: path.clone(),
                        message: "ignoring world-writable plugin directory (chmod o-w to enable)"
                            .to_owned(),
                    });
                    continue;
                }
                let Ok(canonical_root) = fs::canonicalize(&path) else {
                    continue;
                };
                result.watch_dirs.push(canonical_root.clone());
                match read_checked_module(&entry_path, Some(&canonical_root)) {
                    Ok(source) => {
                        let entry_name = entry_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("index.js")
                            .to_owned();
                        result.plugins.push(DiscoveredPlugin {
                            key,
                            entry_path,
                            module_root: Some(canonical_root),
                            entry_module_name: entry_name,
                            entry_source: source,
                            user_owned: *user_owned,
                        });
                    }
                    Err(message) => {
                        result.diagnostics.push(PluginDiagnostic {
                            path: entry_path,
                            message,
                        });
                    }
                }
            } else if meta.is_file() && is_js_extension(name) {
                let key = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name)
                    .to_owned();
                if !seen_keys.insert(key.clone()) {
                    continue;
                }
                match read_checked_module(&path, None) {
                    Ok(source) => {
                        result.plugins.push(DiscoveredPlugin {
                            key,
                            entry_path: path.clone(),
                            module_root: None,
                            entry_module_name: name.to_owned(),
                            entry_source: source,
                            user_owned: *user_owned,
                        });
                    }
                    Err(message) => {
                        result.diagnostics.push(PluginDiagnostic { path, message });
                    }
                }
            }
        }
    }

    result
}

fn find_dir_entry(dir: &Path) -> Option<PathBuf> {
    for candidate in ["index.js", "index.mjs"] {
        let path = dir.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn is_js_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".js") || lower.ends_with(".mjs")
}

/// Read a JS module enforcing `o-w`, regular-file, size cap (`512 KiB`), and optional directory
/// canonical containment.
pub(crate) fn read_checked_module(
    path: &Path,
    confined_root: Option<&Path>,
) -> Result<String, String> {
    let canonical = fs::canonicalize(path).map_err(|err| format!("cannot resolve path: {err}"))?;
    if let Some(root) = confined_root
        && !canonical.starts_with(root)
    {
        return Err("module import escapes plugin directory".to_owned());
    }
    let opened = crate::persistence::regular_file::open(
        &canonical,
        crate::persistence::regular_file::SymlinkPolicy::Follow,
    )
    .map_err(|err| {
        if err.kind() == io::ErrorKind::InvalidInput {
            "plugin module is not a regular file".to_owned()
        } else {
            format!("cannot read module: {err}")
        }
    })?;
    if is_world_writable(&opened.metadata) {
        return Err("ignoring world-writable plugin file (chmod o-w to enable)".to_owned());
    }
    if opened.metadata.len() > MAX_PLUGIN_MODULE_BYTES {
        return Err(format!(
            "plugin module exceeds {} KiB limit",
            MAX_PLUGIN_MODULE_BYTES / 1024
        ));
    }
    let mut bytes = Vec::with_capacity(
        usize::try_from(opened.metadata.len().min(MAX_PLUGIN_MODULE_BYTES)).unwrap_or(0),
    );
    opened
        .file
        .take(MAX_PLUGIN_MODULE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| format!("cannot read module: {err}"))?;
    if bytes.len() as u64 > MAX_PLUGIN_MODULE_BYTES {
        return Err(format!(
            "plugin module exceeds {} KiB limit",
            MAX_PLUGIN_MODULE_BYTES / 1024
        ));
    }
    String::from_utf8(bytes).map_err(|err| format!("cannot read module: {err}"))
}

/// In-memory source bundle captured when a plugin loads so fresh `run()` runtimes never touch disk
/// or race with edits in progress.
#[derive(Clone, Debug)]
pub(crate) struct PluginSourceBundle {
    pub entry_module_name: String,
    pub module_root: Option<PathBuf>,
    pub modules: Arc<Mutex<HashMap<String, String>>>,
}

impl PluginSourceBundle {
    pub(crate) fn new(discovered: &DiscoveredPlugin) -> Self {
        let mut map = HashMap::new();
        map.insert(
            discovered.entry_module_name.clone(),
            discovered.entry_source.clone(),
        );
        Self {
            entry_module_name: discovered.entry_module_name.clone(),
            module_root: discovered.module_root.clone(),
            modules: Arc::new(Mutex::new(map)),
        }
    }

    pub(crate) fn resolver(&self) -> ConfinedResolver {
        ConfinedResolver {
            module_root: self.module_root.clone(),
        }
    }

    pub(crate) fn loader(&self) -> ConfinedLoader {
        ConfinedLoader {
            module_root: self.module_root.clone(),
            modules: Arc::clone(&self.modules),
        }
    }
}

/// ESM resolver permitting ONLY relative `./` / `../` specifiers inside directory plugins.
pub(crate) struct ConfinedResolver {
    module_root: Option<PathBuf>,
}

impl Resolver for ConfinedResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> JsResult<String> {
        let Some(root) = self.module_root.as_deref() else {
            return Err(JsError::new_resolving_message(
                base,
                name,
                "single-file plugins cannot import external modules; use a directory plugin (<name>/index.js)",
            ));
        };
        if !name.starts_with("./") && !name.starts_with("../") {
            return Err(JsError::new_resolving_message(
                base,
                name,
                "only relative './' or '../' imports inside the plugin directory are allowed",
            ));
        }

        let base_dir = Path::new(base).parent().unwrap_or(Path::new(""));
        let joined = base_dir.join(name);
        let normalized = normalize_relative(&joined).ok_or_else(|| {
            JsError::new_resolving_message(base, name, "import path escapes plugin root directory")
        })?;

        let candidate = resolve_disk_candidate(root, &normalized).ok_or_else(|| {
            JsError::new_resolving_message(
                base,
                name,
                "imported module not found inside plugin directory",
            )
        })?;
        let rel = candidate.strip_prefix(root).map_err(|_| {
            JsError::new_resolving_message(base, name, "import path escapes plugin root directory")
        })?;
        Ok(rel.to_string_lossy().replace('\\', "/"))
    }
}

/// ESM loader reading modules strictly within `module_root` (and caching them in `modules`).
pub(crate) struct ConfinedLoader {
    module_root: Option<PathBuf>,
    modules: Arc<Mutex<HashMap<String, String>>>,
}

impl Loader for ConfinedLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> JsResult<Module<'js, Declared>> {
        if let Some(cached) = self
            .modules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(name)
            .cloned()
        {
            return Module::declare(ctx.clone(), name, cached);
        }
        let Some(root) = self.module_root.as_deref() else {
            return Err(JsError::new_loading_message(
                name,
                "module not available in single-file plugin",
            ));
        };
        let normalized = normalize_relative(Path::new(name))
            .ok_or_else(|| JsError::new_loading_message(name, "invalid relative module path"))?;
        let full_path = root.join(&normalized);
        let source = read_checked_module(&full_path, Some(root))
            .map_err(|msg| JsError::new_loading_message(name, msg))?;
        self.modules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(name.to_owned(), source.clone());
        Module::declare(ctx.clone(), name, source)
    }
}

fn normalize_relative(path: &Path) -> Option<PathBuf> {
    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => stack.push(part.to_owned()),
            Component::ParentDir => {
                stack.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if stack.is_empty() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in stack {
        out.push(part);
    }
    Some(out)
}

fn resolve_disk_candidate(root: &Path, normalized_rel: &Path) -> Option<PathBuf> {
    let direct = root.join(normalized_rel);
    let mut candidates = vec![direct.clone()];
    if normalized_rel.extension().is_none() {
        let mut with_js = direct.as_os_str().to_owned();
        with_js.push(".js");
        candidates.push(PathBuf::from(with_js));
        let mut with_mjs = direct.as_os_str().to_owned();
        with_mjs.push(".mjs");
        candidates.push(PathBuf::from(with_mjs));
        candidates.push(direct.join("index.js"));
        candidates.push(direct.join("index.mjs"));
    }
    for candidate in candidates {
        if let Ok(canonical) = fs::canonicalize(&candidate)
            && canonical.is_file()
            && canonical.starts_with(root)
        {
            return Some(canonical);
        }
    }
    None
}
