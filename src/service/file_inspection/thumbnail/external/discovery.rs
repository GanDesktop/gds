//! FreeDesktop `.thumbnailer` directory scanning and INI entry parsing.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};

use crate::persistence::regular_file::{self, SymlinkPolicy};

use super::{
    ThumbnailerInfo, ThumbnailerSpec,
    exec::{find_in_path, has_placeholder, parse_exec_argv},
};

const MAX_THUMBNAILER_ENTRY_BYTES: u64 = 64 * 1024;

/// Resolve FreeDesktop `.thumbnailer` search directories in priority order,
/// tagging user-owned directories with `true`.
///
/// Relative paths in `XDG_DATA_HOME` and `XDG_DATA_DIRS` are ignored per the
/// XDG Base Directory Specification, falling back to `fallback_data_home` and
/// `/usr/local/share:/usr/share` respectively when no valid absolute path remains.
#[cfg(all(test, unix))]
pub(super) fn resolve_thumbnailer_dirs(
    xdg_data_home: Option<&OsStr>,
    xdg_data_dirs: Option<&OsStr>,
    fallback_data_home: Option<&Path>,
) -> Vec<(PathBuf, bool)> {
    crate::service::xdg::resolve_data_dirs_with_origin(
        xdg_data_home,
        xdg_data_dirs,
        fallback_data_home,
    )
    .into_iter()
    .map(|(dir, user)| (dir.join("thumbnailers"), user))
    .collect()
}

pub(super) fn xdg_thumbnailer_dirs() -> Vec<(PathBuf, bool)> {
    crate::service::xdg::data_dirs_with_origin()
        .into_iter()
        .map(|(dir, user)| (dir.join("thumbnailers"), user))
        .collect()
}

pub(super) fn discover_thumbnailers(search_dirs: &[(PathBuf, bool)]) -> Vec<ThumbnailerSpec> {
    let mut seen_names: HashSet<OsString> = HashSet::new();
    let mut specs = Vec::new();

    for (dir, user_override) in search_dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = read_dir
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(OsStr::to_str) == Some("thumbnailer"))
            .collect();
        paths.sort();

        for path in paths {
            let Some(file_name) = path.file_name().map(OsStr::to_os_string) else {
                continue;
            };
            // Higher-priority directories shadow lower-priority files of the same name,
            // including an intentionally empty override used to disable a system entry.
            if !seen_names.insert(file_name) {
                continue;
            }
            let Ok(read) = regular_file::read_to_string_bounded(
                &path,
                MAX_THUMBNAILER_ENTRY_BYTES,
                SymlinkPolicy::Follow,
            ) else {
                continue;
            };
            let id = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Some(spec) = parse_thumbnailer_entry(&id, &path, &read.contents, *user_override)
            {
                specs.push(spec);
            }
        }
    }

    specs
}

pub(super) fn count_unique_mimes(specs: &[ThumbnailerSpec]) -> usize {
    let mut unique = HashSet::new();
    for spec in specs {
        for mime in &spec.info.mime_types {
            unique.insert(mime.as_str());
        }
    }
    unique.len()
}

fn parse_thumbnailer_entry(
    id: &str,
    path: &Path,
    content: &str,
    user_override: bool,
) -> Option<ThumbnailerSpec> {
    let mut in_section = false;
    let mut try_exec: Option<String> = None;
    let mut exec_raw: Option<String> = None;
    let mut mime_raw: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == "[Thumbnailer Entry]";
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "TryExec" => try_exec = Some(value.trim().to_owned()),
            "Exec" => exec_raw = Some(value.trim().to_owned()),
            "MimeType" => mime_raw = Some(value.trim().to_owned()),
            _ => {}
        }
    }

    let exec_raw = exec_raw.filter(|value| !value.is_empty())?;
    let mime_raw = mime_raw.filter(|value| !value.is_empty())?;
    let exec_argv = parse_exec_argv(&exec_raw).ok()?;
    if exec_argv.is_empty() {
        return None;
    }

    let has_input = exec_argv
        .iter()
        .any(|arg| has_placeholder(arg, 'i') || has_placeholder(arg, 'u'));
    let has_output = exec_argv.iter().any(|arg| has_placeholder(arg, 'o'));
    if !has_input || !has_output {
        return None;
    }

    if let Some(try_exec) = try_exec.as_deref().filter(|value| !value.is_empty())
        && find_in_path(try_exec).is_none()
    {
        return None;
    }
    let executable = find_in_path(&exec_argv[0])?;

    let mut mime_types = Vec::new();
    for raw_mime in mime_raw.split(';') {
        let mime = raw_mime.trim().to_ascii_lowercase();
        if mime.is_empty() || !mime.contains('/') {
            continue;
        }
        if !mime_types.contains(&mime) {
            mime_types.push(mime);
        }
    }
    if mime_types.is_empty() {
        return None;
    }

    Some(ThumbnailerSpec {
        info: ThumbnailerInfo {
            id: id.to_owned(),
            path: path.to_path_buf(),
            executable,
            mime_types,
            user_override,
        },
        exec_argv,
    })
}
