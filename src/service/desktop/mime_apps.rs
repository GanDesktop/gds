//! FreeDesktop MIME Apps Specification 1.0.1 explicit default-application lookup.
//!
//! Resolves only explicitly configured `[Default Applications]` entries from
//! `mimeapps.list` files across XDG config and data hierarchies, validating that
//! any winning desktop ID exists as an installed, non-hidden `Type=Application`
//! `.desktop` file. Intentionally does not consult `mimeinfo.cache`.
//!
//! Reference: <https://specifications.freedesktop.org/mime-apps-spec/1.0.1/>.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

use crate::service::{
    desktop::{
        entry::{MAX_DESKTOP_ENTRY_BYTES, try_exec_available},
        mime::MimeDatabase,
    },
    xdg,
};

const DESKTOP_SUFFIX: &str = ".desktop";
const OCTET_STREAM_MIME: &str = "application/octet-stream";

/// Explicitly configured default application for a MIME type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultApp {
    /// An explicitly configured desktop entry ID backed by a valid installed `.desktop` file.
    Explicit(String),
    /// No explicit default application is configured.
    None,
}

impl DefaultApp {
    /// Returns whether the explicit default matches `desktop_id`.
    #[must_use]
    pub fn is_app(&self, desktop_id: &str) -> bool {
        matches!(self, Self::Explicit(id) if id == desktop_id)
    }

    /// Returns whether no explicit default is configured or it matches `desktop_id`.
    #[must_use]
    pub fn is_none_or_app(&self, desktop_id: &str) -> bool {
        match self {
            Self::Explicit(id) => id == desktop_id,
            Self::None => true,
        }
    }
}

/// XDG base directories and desktop names used when searching `mimeapps.list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPaths {
    /// `$XDG_CONFIG_HOME` followed by `$XDG_CONFIG_DIRS` in precedence order.
    pub config_dirs: Vec<PathBuf>,
    /// `$XDG_DATA_HOME` followed by `$XDG_DATA_DIRS` in precedence order.
    pub data_dirs: Vec<PathBuf>,
    /// Lowercased, trimmed desktop names from `XDG_CURRENT_DESKTOP` in precedence order.
    pub desktops: Vec<String>,
}

impl SearchPaths {
    /// Resolve search paths from the process environment via [`xdg`].
    #[must_use]
    pub fn from_env() -> Self {
        let desktops = env::var("XDG_CURRENT_DESKTOP")
            .map(|raw| parse_desktops(&raw))
            .unwrap_or_default();
        Self {
            config_dirs: xdg::config_dirs(),
            data_dirs: xdg::data_dirs(),
            desktops,
        }
    }
}

/// Resolve the explicitly configured default application for `mime` using the process environment.
#[must_use]
pub fn default_app_for_mime(mime: &str, database: Option<&MimeDatabase>) -> DefaultApp {
    default_app_for_mime_in(mime, database, &SearchPaths::from_env())
}

/// Resolve the explicitly configured default application for `mime` within explicit `paths`.
#[must_use]
pub fn default_app_for_mime_in(
    mime: &str,
    database: Option<&MimeDatabase>,
    paths: &SearchPaths,
) -> DefaultApp {
    let trimmed = mime.trim();
    if trimmed.is_empty() {
        return DefaultApp::None;
    }

    let mime_files = load_mime_apps_files(paths);
    if mime_files.is_empty() {
        return DefaultApp::None;
    }

    let chain = build_mime_chain(trimmed, database);
    for candidate_mime in &chain {
        let mut removed: HashSet<&str> = HashSet::new();
        for file in &mime_files {
            if let Some(desktop_ids) = file.defaults.get(candidate_mime) {
                for desktop_id in desktop_ids {
                    if removed.contains(desktop_id.as_str()) {
                        continue;
                    }
                    if desktop_entry_is_usable(&paths.data_dirs, desktop_id) {
                        return DefaultApp::Explicit(desktop_id.clone());
                    }
                }
            }
            if let Some(removed_ids) = file.removed.get(candidate_mime) {
                for desktop_id in removed_ids {
                    removed.insert(desktop_id.as_str());
                }
            }
        }
    }

    DefaultApp::None
}

#[derive(Default)]
struct MimeAppsFile {
    defaults: HashMap<String, Vec<String>>,
    removed: HashMap<String, Vec<String>>,
}

fn parse_desktops(raw: &str) -> Vec<String> {
    let mut desktops = Vec::new();
    for entry in raw.split(':') {
        let normalized = entry.trim().to_ascii_lowercase();
        if !normalized.is_empty()
            && !normalized.contains(['/', '\0'])
            && !desktops.contains(&normalized)
        {
            desktops.push(normalized);
        }
    }
    desktops
}

fn normalized_desktops(desktops: &[String]) -> Vec<String> {
    let mut normalized = Vec::with_capacity(desktops.len());
    for entry in desktops {
        let name = entry.trim().to_ascii_lowercase();
        if !name.is_empty() && !name.contains(['/', '\0']) && !normalized.contains(&name) {
            normalized.push(name);
        }
    }
    normalized
}

fn load_mime_apps_files(paths: &SearchPaths) -> Vec<MimeAppsFile> {
    let desktops = normalized_desktops(&paths.desktops);
    let mut files = Vec::new();
    let mut seen = HashSet::new();

    let mut push_dir = |dir: &Path| {
        for desktop in &desktops {
            let desktop_file = dir.join(format!("{desktop}-mimeapps.list"));
            if seen.insert(desktop_file.clone())
                && let Some(parsed) = read_mime_apps_file(&desktop_file)
            {
                files.push(parsed);
            }
        }
        let generic_file = dir.join("mimeapps.list");
        if seen.insert(generic_file.clone())
            && let Some(parsed) = read_mime_apps_file(&generic_file)
        {
            files.push(parsed);
        }
    };

    for dir in &paths.config_dirs {
        push_dir(dir);
    }
    for dir in &paths.data_dirs {
        push_dir(&dir.join("applications"));
    }

    files
}

fn read_mime_apps_file(path: &Path) -> Option<MimeAppsFile> {
    let raw = fs::read_to_string(path).ok()?;
    Some(parse_mime_apps(&raw))
}

fn parse_mime_apps(raw: &str) -> MimeAppsFile {
    let mut parsed = MimeAppsFile::default();

    for_each_ini_entry(raw, |group, key, value| {
        let parse_ids = || {
            value
                .split(';')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        match group {
            "Default Applications" => {
                parsed.defaults.insert(key.to_owned(), parse_ids());
            }
            "Removed Associations" => {
                parsed
                    .removed
                    .entry(key.to_owned())
                    .or_default()
                    .extend(parse_ids());
            }
            _ => {}
        }
    });

    parsed
}

fn for_each_ini_entry<'a>(raw: &'a str, mut on_entry: impl FnMut(&'a str, &'a str, &'a str)) {
    let content = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut current_group: Option<&str> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            current_group = rest.strip_suffix(']').map(str::trim);
            continue;
        }
        let Some(group) = current_group else {
            continue;
        };
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                on_entry(group, key, value.trim());
            }
        }
    }
}

fn build_mime_chain(mime: &str, database: Option<&MimeDatabase>) -> Vec<String> {
    let Some(db) = database else {
        return vec![mime.to_owned()];
    };

    let canonical = db.unalias(mime).into_owned();
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();

    visited.insert(canonical.clone());
    queue.push_back(canonical);

    while let Some(current) = queue.pop_front() {
        for parent in db.direct_parents(&current) {
            if parent == OCTET_STREAM_MIME || parent == "*/*" {
                continue;
            }
            if visited.insert(parent.clone()) {
                queue.push_back(parent);
            }
        }
        chain.push(current);
    }

    chain
}

fn is_valid_desktop_id(desktop_id: &str) -> bool {
    desktop_id.len() > DESKTOP_SUFFIX.len()
        && desktop_id.ends_with(DESKTOP_SUFFIX)
        && !desktop_id.contains(['/', '\\', '\0'])
}

fn desktop_entry_is_usable(data_dirs: &[PathBuf], desktop_id: &str) -> bool {
    if !is_valid_desktop_id(desktop_id) {
        return false;
    }

    for data_dir in data_dirs {
        let apps_dir = data_dir.join("applications");
        if let Some(path) = find_in_applications_dir(&apps_dir, desktop_id) {
            // The highest-precedence file shadows lower data directories (including masks).
            return is_valid_desktop_file(&path);
        }
    }

    false
}

fn find_in_applications_dir(dir: &Path, remaining: &str) -> Option<PathBuf> {
    let direct = dir.join(remaining);
    if fs::symlink_metadata(&direct).is_ok_and(|meta| !meta.is_dir()) {
        return Some(direct);
    }

    for (idx, _) in remaining.match_indices('-') {
        let (prefix, rest_with_hyphen) = remaining.split_at(idx);
        let Some(rest) = rest_with_hyphen.strip_prefix('-') else {
            continue;
        };
        if prefix.is_empty() || rest.is_empty() || prefix == "." || prefix == ".." {
            continue;
        }
        let subdir = dir.join(prefix);
        if subdir.is_dir()
            && let Some(found) = find_in_applications_dir(&subdir, rest)
        {
            return Some(found);
        }
    }

    None
}

fn is_valid_desktop_file(path: &Path) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }

    let mut bytes = Vec::new();
    if file
        .take(MAX_DESKTOP_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_DESKTOP_ENTRY_BYTES {
        return false;
    }
    let Ok(raw) = String::from_utf8(bytes) else {
        return false;
    };

    let mut has_desktop_entry = false;
    let mut hidden = false;
    let mut entry_type: Option<&str> = None;
    let mut try_exec: Option<&str> = None;

    for_each_ini_entry(&raw, |group, key, value| {
        if group != "Desktop Entry" {
            return;
        }
        has_desktop_entry = true;
        match key {
            "Hidden" => hidden = value == "true",
            "Type" => entry_type = Some(value),
            "TryExec" => try_exec = Some(value),
            _ => {}
        }
    });

    if !has_desktop_entry || hidden || entry_type != Some("Application") {
        return false;
    }

    if let Some(program) = try_exec.filter(|program| !program.is_empty())
        && !try_exec_available(program)
    {
        return false;
    }

    true
}

#[cfg(test)]
mod tests;
