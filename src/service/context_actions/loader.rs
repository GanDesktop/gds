//! Discovery and validation of `actions/*.toml` manifests and drop-in `scripts/` trees.

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    persistence::regular_file::{self, SymlinkPolicy},
    service::{desktop::entry::try_exec_available, xdg},
};

use super::model::{
    ActionSource, ActionSpec, BackgroundNotify, CloseOnExit, CommandSpec, CountRule, CwdPolicy,
    DEFAULT_MAX_SPAWNS, ExecutionMode, GlobFilter, IconSpec, LocalizedText, MAX_ALLOWED_SPAWNS,
    MenuSpec, PatternList, Placement, Predicate, RawActionsFile, RunSpec, SCHEMA_VERSION,
    TargetSurface, compile_glob_filter, parse_argv_templates, parse_capabilities, parse_cwd,
    parse_icon, parse_pattern_list, parse_selection,
};

/// Upper bound on bytes read from one `actions/*.toml` configuration file.
pub const MAX_ACTION_FILE_BYTES: u64 = 128 * 1024;

/// Maximum directory nesting depth scanned under `scripts/`.
pub const MAX_SCRIPT_DEPTH: usize = 4;

/// Maximum total executable scripts loaded across all `scripts/` roots.
pub const MAX_SCRIPTS: usize = 128;

/// Prefix for synthetic submenu IDs generated from subdirectories under `scripts/`.
pub(super) const SCRIPT_MENU_PREFIX: &str = "__gds_script_dir__:";

/// Non-fatal diagnostic reported while loading an action manifest or script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

/// Ordered XDG search directories for native GDS Files context actions and scripts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchDirs {
    /// `(actions_dir, user_owned)` in descending precedence order.
    pub action_dirs: Vec<(PathBuf, bool)>,
    /// `(scripts_dir, user_owned)` in descending precedence order.
    pub script_dirs: Vec<(PathBuf, bool)>,
}

impl SearchDirs {
    /// Directories to watch for live hot-reloading, including existing parent anchors so
    /// creating `actions/` or `scripts/` after startup still triggers reloads.
    #[must_use]
    pub fn watch_targets(&self, extra_subdirs: &[PathBuf]) -> Vec<PathBuf> {
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        let mut push = |path: PathBuf| {
            if seen.insert(path.clone()) {
                targets.push(path);
            }
        };

        for (dir, _) in self.action_dirs.iter().chain(self.script_dirs.iter()) {
            push(dir.clone());
            // Watch existing ancestors up to the XDG config root so mkdir(gds/app/files/actions)
            // after launch is caught immediately.
            let mut ancestor = dir.parent();
            let mut steps = 0usize;
            while let Some(parent) = ancestor
                && steps < 4
            {
                if parent.is_dir() {
                    push(parent.to_path_buf());
                    break;
                }
                push(parent.to_path_buf());
                ancestor = parent.parent();
                steps += 1;
            }
        }
        for sub in extra_subdirs {
            push(sub.clone());
        }
        targets
    }
}

/// Resolve standard GDS Files context-menu search directories:
/// `$XDG_CONFIG_HOME/gds/app/files/{actions,scripts}` overriding
/// `$XDG_CONFIG_DIRS/gds/app/files/{actions,scripts}`.
#[must_use]
pub fn resolve_files_search_dirs() -> SearchDirs {
    let base_dirs = xdg::config_dirs_with_origin();
    search_dirs_from_config_bases(&base_dirs)
}

#[must_use]
pub(super) fn search_dirs_from_config_bases(bases: &[(PathBuf, bool)]) -> SearchDirs {
    let mut action_dirs = Vec::with_capacity(bases.len());
    let mut script_dirs = Vec::with_capacity(bases.len());
    for (base, user_owned) in bases {
        let app_root = base.join("gds/app/files");
        action_dirs.push((app_root.join("actions"), *user_owned));
        script_dirs.push((app_root.join("scripts"), *user_owned));
    }
    SearchDirs {
        action_dirs,
        script_dirs,
    }
}

/// Immutable snapshot of validated menus, actions, scripts, and load diagnostics.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub menus: Vec<MenuSpec>,
    pub actions: Vec<ActionSpec>,
    pub diagnostics: Vec<ConfigDiagnostic>,
    pub script_watch_dirs: Vec<PathBuf>,
}

impl Catalog {
    /// Look up one action by its stable identifier.
    #[must_use]
    pub fn action(&self, id: &str) -> Option<&ActionSpec> {
        self.actions.iter().find(|action| action.id == id)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
}

/// Synchronously scan and validate all TOML action manifests and drop-in scripts under `dirs`.
/// Call from a background blocking worker, never on the UI thread.
#[must_use]
pub fn load_from_dirs(dirs: &SearchDirs) -> Catalog {
    let mut catalog = Catalog::default();
    let mut seen_menu_ids: HashSet<String> = HashSet::new();
    let mut seen_action_ids: HashSet<String> = HashSet::new();

    load_toml_actions(dirs, &mut catalog, &mut seen_menu_ids, &mut seen_action_ids);
    load_scripts(dirs, &mut catalog, &mut seen_menu_ids, &mut seen_action_ids);
    break_submenu_cycles(&mut catalog);

    catalog
}

fn load_toml_actions(
    dirs: &SearchDirs,
    catalog: &mut Catalog,
    seen_menu_ids: &mut HashSet<String>,
    seen_action_ids: &mut HashSet<String>,
) {
    let mut seen_files: HashSet<OsString> = HashSet::new();
    let mut try_exec_cache: HashMap<String, bool> = HashMap::new();

    for (dir, user_owned) in &dirs.action_dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = read_dir
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
            })
            .collect();
        paths.sort();

        for path in paths {
            let Some(file_name) = path.file_name().map(OsStr::to_os_string) else {
                continue;
            };
            // Higher-priority config directories shadow lower-priority files of the same name.
            if !seen_files.insert(file_name) {
                continue;
            }
            let read = match regular_file::read_to_string_bounded(
                &path,
                MAX_ACTION_FILE_BYTES,
                SymlinkPolicy::Follow,
            ) {
                Ok(read) => read,
                Err(error) => {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path,
                        message: format!("cannot read action manifest: {error}"),
                    });
                    continue;
                }
            };
            if is_world_writable(&read.metadata) {
                catalog.diagnostics.push(ConfigDiagnostic {
                    path,
                    message: "ignoring world-writable action manifest (chmod o-w to enable)"
                        .to_owned(),
                });
                continue;
            }
            if read.contents.trim().is_empty() {
                // Intentionally empty override disables a shadowed system manifest cleanly.
                continue;
            }
            let parsed: RawActionsFile = match toml::from_str(&read.contents) {
                Ok(parsed) => parsed,
                Err(error) => {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path,
                        message: format!("invalid TOML syntax: {error}"),
                    });
                    continue;
                }
            };
            if parsed.version != SCHEMA_VERSION {
                catalog.diagnostics.push(ConfigDiagnostic {
                    path,
                    message: format!(
                        "unsupported schema version {} (expected {SCHEMA_VERSION})",
                        parsed.version
                    ),
                });
                continue;
            }

            let source = ActionSource::Toml {
                path: path.clone(),
                user_owned: *user_owned,
            };

            for raw_menu in parsed.menus {
                let id = raw_menu.id.trim().to_owned();
                if id.is_empty() || id.starts_with(SCRIPT_MENU_PREFIX) {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path: path.clone(),
                        message: format!("invalid menu id `{}`", raw_menu.id),
                    });
                    continue;
                }
                if !raw_menu.label.has_content() {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path: path.clone(),
                        message: format!("menu `{id}` has an empty label"),
                    });
                    continue;
                }
                let icon = match raw_menu.icon.map(parse_icon).transpose() {
                    Ok(icon) => icon,
                    Err(detail) => {
                        catalog.diagnostics.push(ConfigDiagnostic {
                            path: path.clone(),
                            message: format!("menu `{id}`: {detail}"),
                        });
                        continue;
                    }
                };
                if !seen_menu_ids.insert(id.clone()) {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path: path.clone(),
                        message: format!("duplicate menu id `{id}`; keeping earlier definition"),
                    });
                    continue;
                }
                let parent = raw_menu
                    .parent
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty());
                catalog.menus.push(MenuSpec {
                    id,
                    source: source.clone(),
                    label: raw_menu.label,
                    icon,
                    parent,
                    placement: raw_menu.placement,
                    order: raw_menu.order,
                    is_script_folder: false,
                });
            }

            for raw_action in parsed.actions {
                let id = raw_action.id.trim().to_owned();
                if id.is_empty() {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path: path.clone(),
                        message: "action has an empty id".to_owned(),
                    });
                    continue;
                }
                if !raw_action.label.has_content() {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path: path.clone(),
                        message: format!("action `{id}` has an empty label"),
                    });
                    continue;
                }
                if !seen_action_ids.insert(id.clone()) {
                    catalog.diagnostics.push(ConfigDiagnostic {
                        path: path.clone(),
                        message: format!("duplicate action id `{id}`; keeping earlier definition"),
                    });
                    continue;
                }
                match validate_raw_action(id, raw_action, &source, &mut try_exec_cache) {
                    Ok(Some(action)) => catalog.actions.push(action),
                    Ok(None) => {} // Filtered cleanly because a `try_exec` dependency is absent.
                    Err(detail) => {
                        catalog.diagnostics.push(ConfigDiagnostic {
                            path: path.clone(),
                            message: detail,
                        });
                    }
                }
            }
        }
    }
}

fn validate_raw_action(
    id: String,
    raw: super::model::RawAction,
    source: &ActionSource,
    try_exec_cache: &mut HashMap<String, bool>,
) -> Result<Option<ActionSpec>, String> {
    let icon = raw
        .icon
        .map(parse_icon)
        .transpose()
        .map_err(|detail| format!("action `{id}`: {detail}"))?;

    let selection = parse_selection(raw.when.selection, raw.when.surface)
        .map_err(|detail| format!("action `{id}`: {detail}"))?;

    let schemes = match raw.when.schemes {
        Some(list) => parse_pattern_list(list, false),
        None => PatternList {
            include: vec!["file".to_owned()],
            exclude: Vec::new(),
        },
    };
    let mime_types = parse_pattern_list(raw.when.mime_types, false);
    let extensions = parse_pattern_list(raw.when.extensions, true);
    let case_sensitive = raw.when.case_sensitive.unwrap_or(true);
    let basenames = compile_glob_filter(&raw.when.basenames, case_sensitive, false)
        .map_err(|detail| format!("action `{id}` basenames: {detail}"))?;
    let folders = compile_glob_filter(&raw.when.folders, true, true)
        .map_err(|detail| format!("action `{id}` folders: {detail}"))?;
    let capabilities = parse_capabilities(&raw.when.capabilities)
        .map_err(|detail| format!("action `{id}`: {detail}"))?;

    let argv =
        parse_argv_templates(&raw.run.argv).map_err(|detail| format!("action `{id}`: {detail}"))?;
    let cwd = parse_cwd(raw.run.cwd).map_err(|detail| format!("action `{id}`: {detail}"))?;
    let max_spawns = match raw.run.max_spawns {
        Some(0) => return Err(format!("action `{id}`: `max_spawns` must be at least 1")),
        Some(n) => n.min(MAX_ALLOWED_SPAWNS),
        None => DEFAULT_MAX_SPAWNS,
    };
    let timeout = raw
        .run
        .timeout_secs
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs);

    for program in raw.when.try_exec {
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

    let submenu = raw
        .submenu
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    Ok(Some(ActionSpec {
        id,
        source: source.clone(),
        label: raw.label,
        tooltip: raw.tooltip.filter(LocalizedText::has_content),
        icon,
        submenu,
        placement: raw.placement,
        order: raw.order,
        destructive: raw.destructive,
        predicate: Predicate {
            surface: raw.when.surface,
            selection,
            schemes,
            kinds: raw.when.kinds,
            mime_types,
            extensions,
            basenames,
            folders,
            capabilities,
        },
        run: RunSpec {
            command: CommandSpec::Argv(argv),
            cwd,
            mode: raw.run.mode,
            close_on_exit: raw.run.close_on_exit,
            notify: raw.run.notify,
            timeout,
            max_spawns,
            env: raw.run.env.into_iter().collect(),
        },
        is_script: false,
    }))
}

fn load_scripts(
    dirs: &SearchDirs,
    catalog: &mut Catalog,
    seen_menu_ids: &mut HashSet<String>,
    seen_action_ids: &mut HashSet<String>,
) {
    let mut seen_rel_paths: HashSet<PathBuf> = HashSet::new();
    let mut loaded_count = 0usize;

    for (root, user_owned) in &dirs.script_dirs {
        if !root.is_dir() || loaded_count >= MAX_SCRIPTS {
            continue;
        }
        let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
        if let Ok(meta) = fs::metadata(root)
            && let Some(id) = dir_identity(&meta)
        {
            visited_dirs.insert(id);
        }
        walk_script_dir(
            root,
            root,
            0,
            *user_owned,
            &mut visited_dirs,
            &mut seen_rel_paths,
            &mut loaded_count,
            catalog,
            seen_menu_ids,
            seen_action_ids,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_script_dir(
    root: &Path,
    current: &Path,
    depth: usize,
    user_owned: bool,
    visited_dirs: &mut HashSet<(u64, u64)>,
    seen_rel_paths: &mut HashSet<PathBuf>,
    loaded_count: &mut usize,
    catalog: &mut Catalog,
    seen_menu_ids: &mut HashSet<String>,
    seen_action_ids: &mut HashSet<String>,
) {
    let Ok(read_dir) = fs::read_dir(current) else {
        return;
    };
    let mut entries: Vec<(OsString, PathBuf)> = read_dir
        .filter_map(Result::ok)
        .map(|entry| (entry.file_name(), entry.path()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (file_name, path) in entries {
        if *loaded_count >= MAX_SCRIPTS {
            break;
        }
        let bytes = file_name.as_encoded_bytes();
        if bytes.starts_with(b".") || bytes.ends_with(b"~") {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth >= MAX_SCRIPT_DEPTH {
                continue;
            }
            if let Some(id) = dir_identity(&meta)
                && !visited_dirs.insert(id)
            {
                continue;
            }
            catalog.script_watch_dirs.push(path.clone());
            walk_script_dir(
                root,
                &path,
                depth + 1,
                user_owned,
                visited_dirs,
                seen_rel_paths,
                loaded_count,
                catalog,
                seen_menu_ids,
                seen_action_ids,
            );
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_buf = rel.to_path_buf();
        if !seen_rel_paths.insert(rel_buf.clone()) {
            continue;
        }
        if is_world_writable(&meta) {
            catalog.diagnostics.push(ConfigDiagnostic {
                path,
                message: "ignoring world-writable script (chmod o-w to enable)".to_owned(),
            });
            continue;
        }
        if !is_executable_script(&path) {
            continue;
        }

        let submenu =
            ensure_script_submenu_chain(rel.parent(), &path, user_owned, catalog, seen_menu_ids);
        let label_text = file_name.to_string_lossy().into_owned();
        let action_id = format!("__gds_script__:{}", rel_buf.to_string_lossy());
        if !seen_action_ids.insert(action_id.clone()) {
            continue;
        }
        *loaded_count += 1;

        catalog.actions.push(ActionSpec {
            id: action_id,
            source: ActionSource::Script {
                path: path.clone(),
                user_owned,
            },
            label: LocalizedText::Plain(label_text),
            tooltip: None,
            icon: Some(IconSpec::Builtin("file-terminal".to_owned())),
            submenu,
            placement: Placement::Actions,
            order: 0,
            destructive: false,
            predicate: Predicate {
                surface: TargetSurface::Both,
                selection: CountRule::Any,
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
            },
            run: RunSpec {
                command: CommandSpec::Script(path),
                cwd: CwdPolicy::Current,
                mode: ExecutionMode::Background,
                close_on_exit: CloseOnExit::Never,
                notify: BackgroundNotify::Always,
                timeout: None,
                max_spawns: DEFAULT_MAX_SPAWNS,
                env: Vec::new(),
            },
            is_script: true,
        });
    }
}

fn ensure_script_submenu_chain(
    rel_parent: Option<&Path>,
    script_path: &Path,
    user_owned: bool,
    catalog: &mut Catalog,
    seen_menu_ids: &mut HashSet<String>,
) -> Option<String> {
    let rel_parent = rel_parent.filter(|p| !p.as_os_str().is_empty())?;
    let mut accumulated = PathBuf::new();
    let mut parent_id: Option<String> = None;

    for component in rel_parent.components() {
        accumulated.push(component.as_os_str());
        let id = format!("{SCRIPT_MENU_PREFIX}{}", accumulated.to_string_lossy());
        if seen_menu_ids.insert(id.clone()) {
            catalog.menus.push(MenuSpec {
                id: id.clone(),
                source: ActionSource::Script {
                    path: script_path.to_path_buf(),
                    user_owned,
                },
                label: LocalizedText::Plain(component.as_os_str().to_string_lossy().into_owned()),
                icon: Some(IconSpec::Builtin("folder".to_owned())),
                parent: parent_id.clone(),
                placement: Placement::Actions,
                order: 0,
                is_script_folder: true,
            });
        }
        parent_id = Some(id);
    }
    parent_id
}

fn break_submenu_cycles(catalog: &mut Catalog) {
    let parent_map: HashMap<String, Option<String>> = catalog
        .menus
        .iter()
        .map(|menu| (menu.id.clone(), menu.parent.clone()))
        .collect();

    let mut cyclic_ids: HashSet<String> = HashSet::new();
    for menu in &catalog.menus {
        let mut visited: HashSet<&str> = HashSet::new();
        visited.insert(menu.id.as_str());
        let mut cursor = menu.parent.as_deref();
        while let Some(next_id) = cursor {
            if !visited.insert(next_id) {
                cyclic_ids.insert(menu.id.clone());
                break;
            }
            cursor = parent_map.get(next_id).and_then(Option::as_deref);
        }
    }

    for menu in &mut catalog.menus {
        if cyclic_ids.contains(&menu.id) {
            let source_path = match &menu.source {
                ActionSource::Toml { path, .. } | ActionSource::Script { path, .. } => path.clone(),
            };
            catalog.diagnostics.push(ConfigDiagnostic {
                path: source_path,
                message: format!(
                    "submenu `{}` has a circular parent reference; detaching parent",
                    menu.id
                ),
            });
            menu.parent = None;
        }
    }
}

fn is_world_writable(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o002 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

fn is_executable_script(path: &Path) -> bool {
    #[cfg(unix)]
    {
        nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}

fn dir_identity(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}
