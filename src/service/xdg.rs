//! Shared XDG Base Directory Specification path resolution.
//!
//! Reference: <https://specifications.freedesktop.org/basedir-spec/latest/>.

use std::{
    collections::HashSet,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use directories::BaseDirs;

/// Default system `XDG_DATA_DIRS` when unset, empty, or containing only relative entries.
pub const DEFAULT_DATA_DIRS: [&str; 2] = ["/usr/local/share", "/usr/share"];

/// Default system `XDG_CONFIG_DIRS` when unset, empty, or containing only relative entries.
pub const DEFAULT_CONFIG_DIRS: [&str; 1] = ["/etc/xdg"];

/// Resolve XDG data base directories in precedence order, tagging whether each entry
/// originated from the user's `XDG_DATA_HOME` (`true`) or system `XDG_DATA_DIRS` (`false`).
///
/// Relative paths in `xdg_data_home`, `fallback_data_home`, and `xdg_data_dirs` are ignored
/// per the XDG Base Directory Specification, and duplicate directories are removed while
/// preserving first-seen precedence.
#[must_use]
pub fn resolve_data_dirs_with_origin(
    xdg_data_home: Option<&OsStr>,
    xdg_data_dirs: Option<&OsStr>,
    fallback_data_home: Option<&Path>,
) -> Vec<(PathBuf, bool)> {
    resolve_dirs_with_origin(
        xdg_data_home,
        xdg_data_dirs,
        fallback_data_home,
        &DEFAULT_DATA_DIRS,
    )
}

/// Resolve XDG data base directories (`$XDG_DATA_HOME`, then `$XDG_DATA_DIRS`) from explicit
/// inputs per the XDG Base Directory Specification.
#[must_use]
pub fn resolve_data_dirs(
    xdg_data_home: Option<&OsStr>,
    xdg_data_dirs: Option<&OsStr>,
    fallback_data_home: Option<&Path>,
) -> Vec<PathBuf> {
    resolve_data_dirs_with_origin(xdg_data_home, xdg_data_dirs, fallback_data_home)
        .into_iter()
        .map(|(dir, _)| dir)
        .collect()
}

/// Resolve XDG config base directories in precedence order, tagging whether each entry
/// originated from the user's `XDG_CONFIG_HOME` (`true`) or system `XDG_CONFIG_DIRS` (`false`).
#[must_use]
pub fn resolve_config_dirs_with_origin(
    xdg_config_home: Option<&OsStr>,
    xdg_config_dirs: Option<&OsStr>,
    fallback_config_home: Option<&Path>,
) -> Vec<(PathBuf, bool)> {
    resolve_dirs_with_origin(
        xdg_config_home,
        xdg_config_dirs,
        fallback_config_home,
        &DEFAULT_CONFIG_DIRS,
    )
}

/// Resolve XDG config base directories (`$XDG_CONFIG_HOME`, then `$XDG_CONFIG_DIRS`) from
/// explicit inputs per the XDG Base Directory Specification.
#[must_use]
pub fn resolve_config_dirs(
    xdg_config_home: Option<&OsStr>,
    xdg_config_dirs: Option<&OsStr>,
    fallback_config_home: Option<&Path>,
) -> Vec<PathBuf> {
    resolve_config_dirs_with_origin(xdg_config_home, xdg_config_dirs, fallback_config_home)
        .into_iter()
        .map(|(dir, _)| dir)
        .collect()
}

/// Resolve active XDG data base directories from the process environment, tagging user-home
/// entries with `true`.
#[must_use]
pub fn data_dirs_with_origin() -> Vec<(PathBuf, bool)> {
    let xdg_data_home = env::var_os("XDG_DATA_HOME");
    let xdg_data_dirs = env::var_os("XDG_DATA_DIRS");
    let fallback = BaseDirs::new().map(|base| base.data_dir().to_path_buf());
    resolve_data_dirs_with_origin(
        xdg_data_home.as_deref(),
        xdg_data_dirs.as_deref(),
        fallback.as_deref(),
    )
}

/// Resolve active XDG data base directories from the process environment in precedence order.
#[must_use]
pub fn data_dirs() -> Vec<PathBuf> {
    data_dirs_with_origin()
        .into_iter()
        .map(|(dir, _)| dir)
        .collect()
}

/// Resolve active XDG config base directories from the process environment, tagging user-home
/// entries with `true`.
#[must_use]
pub fn config_dirs_with_origin() -> Vec<(PathBuf, bool)> {
    let xdg_config_home = env::var_os("XDG_CONFIG_HOME");
    let xdg_config_dirs = env::var_os("XDG_CONFIG_DIRS");
    let fallback = BaseDirs::new().map(|base| base.config_dir().to_path_buf());
    resolve_config_dirs_with_origin(
        xdg_config_home.as_deref(),
        xdg_config_dirs.as_deref(),
        fallback.as_deref(),
    )
}

/// Resolve active XDG config base directories from the process environment in precedence order.
#[must_use]
pub fn config_dirs() -> Vec<PathBuf> {
    config_dirs_with_origin()
        .into_iter()
        .map(|(dir, _)| dir)
        .collect()
}

fn resolve_dirs_with_origin(
    home_env: Option<&OsStr>,
    dirs_env: Option<&OsStr>,
    fallback_home: Option<&Path>,
    default_dirs: &[&str],
) -> Vec<(PathBuf, bool)> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |dir: PathBuf, is_user: bool| {
        if seen.insert(dir.clone()) {
            dirs.push((dir, is_user));
        }
    };

    if let Some(home) = home_env
        .filter(|value| !value.is_empty())
        .map(Path::new)
        .filter(|path| path.is_absolute())
    {
        push(home.to_path_buf(), true);
    } else if let Some(fallback) = fallback_home.filter(|path| path.is_absolute()) {
        push(fallback.to_path_buf(), true);
    }

    let system_dirs: Vec<PathBuf> = dirs_env
        .filter(|value| !value.is_empty())
        .map(|raw| {
            env::split_paths(raw)
                .filter(|path| !path.as_os_str().is_empty() && path.is_absolute())
                .collect::<Vec<_>>()
        })
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| default_dirs.iter().map(PathBuf::from).collect());

    for dir in system_dirs {
        push(dir, false);
    }

    dirs
}

#[cfg(test)]
mod tests;
