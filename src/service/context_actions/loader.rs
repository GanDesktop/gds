//! Discovery and validation of drop-in executable `scripts/` trees across XDG config directories.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use crate::service::xdg;

/// Maximum directory nesting depth scanned under `scripts/`.
pub const MAX_SCRIPT_DEPTH: usize = 4;

/// Maximum total executable scripts loaded across all `scripts/` roots.
pub const MAX_SCRIPTS: usize = 128;

/// Non-fatal diagnostic reported while scanning drop-in scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

/// Ordered XDG search directories for drop-in GDS Files `scripts/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptDirs {
    /// `(scripts_dir, user_owned)` in descending precedence order.
    pub script_dirs: Vec<(PathBuf, bool)>,
}

impl ScriptDirs {
    /// Directory targets to watch for live hot-reloading (missing directories are followed via
    /// their existing ancestors by [`crate::service::desktop::watch::Sources::set_directories`]).
    #[must_use]
    pub fn watch_targets(&self, extra_subdirs: &[PathBuf]) -> Vec<PathBuf> {
        merge_watch_targets(&self.script_dirs, extra_subdirs)
    }
}

/// Deduplicate ordered `(dir, user_owned)` search roots and extra watched subdirectories while
/// preserving precedence order.
pub(crate) fn merge_watch_targets(
    base_dirs: &[(PathBuf, bool)],
    extra_dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for (dir, _) in base_dirs {
        if seen.insert(dir.clone()) {
            targets.push(dir.clone());
        }
    }
    for sub in extra_dirs {
        if seen.insert(sub.clone()) {
            targets.push(sub.clone());
        }
    }
    targets
}

/// Resolve standard GDS Files drop-in script directories:
/// `$XDG_CONFIG_HOME/gds/app/files/scripts` overriding `$XDG_CONFIG_DIRS/gds/app/files/scripts`.
#[must_use]
pub fn resolve_files_script_dirs() -> ScriptDirs {
    let script_dirs = xdg::config_dirs_with_origin()
        .into_iter()
        .map(|(base, user_owned)| (base.join("gds/app/files/scripts"), user_owned))
        .collect();
    ScriptDirs { script_dirs }
}

/// One executable script or nested folder discovered under `scripts/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptNode {
    Script {
        label: String,
        path: PathBuf,
    },
    Folder {
        label: String,
        children: Vec<ScriptNode>,
    },
}

impl ScriptNode {
    fn sort_key(&self) -> (String, &str) {
        match self {
            Self::Script { label, .. } | Self::Folder { label, .. } => {
                (label.to_lowercase(), label.as_str())
            }
        }
    }
}

/// Immutable snapshot of discovered executable scripts and load diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptCatalog {
    pub nodes: Vec<ScriptNode>,
    pub diagnostics: Vec<ScriptDiagnostic>,
    pub watch_dirs: Vec<PathBuf>,
}

impl ScriptCatalog {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

#[derive(Default)]
struct FolderBuilder {
    scripts: Vec<(String, PathBuf)>,
    folders: HashMap<String, FolderBuilder>,
}

impl FolderBuilder {
    fn insert(&mut self, rel_path: &Path, abs_path: PathBuf) {
        let components: Vec<String> = rel_path
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let Some((file_name, dirs)) = components.split_last() else {
            return;
        };
        let mut cursor = self;
        for dir in dirs {
            cursor = cursor.folders.entry(dir.clone()).or_default();
        }
        cursor.scripts.push((file_name.clone(), abs_path));
    }

    fn finish(self) -> Vec<ScriptNode> {
        let mut nodes = Vec::with_capacity(self.scripts.len() + self.folders.len());
        for (label, path) in self.scripts {
            nodes.push(ScriptNode::Script { label, path });
        }
        for (label, sub) in self.folders {
            let children = sub.finish();
            if !children.is_empty() {
                nodes.push(ScriptNode::Folder { label, children });
            }
        }
        nodes.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        nodes
    }
}

/// Synchronously scan all drop-in executable scripts under `dirs`.
/// Call from a background blocking worker, never on the UI thread.
#[must_use]
pub fn load_scripts_from_dirs(dirs: &ScriptDirs) -> ScriptCatalog {
    let mut diagnostics = Vec::new();
    let mut watch_dirs = Vec::new();
    let mut tree = FolderBuilder::default();
    let mut seen_rel_paths: HashSet<PathBuf> = HashSet::new();
    let mut loaded_count = 0usize;

    for (root, _) in &dirs.script_dirs {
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
            &mut visited_dirs,
            &mut seen_rel_paths,
            &mut loaded_count,
            &mut tree,
            &mut diagnostics,
            &mut watch_dirs,
        );
    }

    ScriptCatalog {
        nodes: tree.finish(),
        diagnostics,
        watch_dirs,
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_script_dir(
    root: &Path,
    current: &Path,
    depth: usize,
    visited_dirs: &mut HashSet<(u64, u64)>,
    seen_rel_paths: &mut HashSet<PathBuf>,
    loaded_count: &mut usize,
    tree: &mut FolderBuilder,
    diagnostics: &mut Vec<ScriptDiagnostic>,
    watch_dirs: &mut Vec<PathBuf>,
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
            watch_dirs.push(path.clone());
            walk_script_dir(
                root,
                &path,
                depth + 1,
                visited_dirs,
                seen_rel_paths,
                loaded_count,
                tree,
                diagnostics,
                watch_dirs,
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
            diagnostics.push(ScriptDiagnostic {
                path,
                message: "ignoring world-writable script (chmod o-w to enable)".to_owned(),
            });
            continue;
        }
        if !is_executable_script(&path) {
            continue;
        }

        *loaded_count += 1;
        tree.insert(&rel_buf, path);
    }
}

pub(crate) fn is_world_writable(metadata: &fs::Metadata) -> bool {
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
