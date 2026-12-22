//! Compound-extension-aware archive naming, collision numbering, and Extract Here planning.

use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Component, Path, PathBuf},
};

use gds::service::archive::{ArchiveIndex, WriteFormat};

use super::super::names;

const MAX_COLLISION_ATTEMPTS: u32 = 10_000;
const FALLBACK_ARCHIVE_NAME: &str = "archive";

const COMPOUND_TAR_EXTS: &[&str] = &["gz", "bz2", "xz", "zst"];
const SIMPLE_ARCHIVE_EXTS: &[&str] = &[
    "tgz", "tbz2", "tbz", "txz", "tzst", "zip", "7z", "tar", "gz", "bz2", "xz", "zst",
];

/// Plan describing where "Extract Here" writes and what top-level names to reveal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtractHerePlan {
    pub target_dir: PathBuf,
    pub create_subfolder: bool,
    pub expected_reveal_names: Vec<String>,
}

/// Computes a clean stem for `archive_path`, stripping compound `.tar.<ext>` and single
/// archive extensions while leaving non-archive extensions and leading-dot names intact.
pub(crate) fn archive_stem(archive_path: &Path) -> OsString {
    let Some(name) = archive_path.file_name().filter(|n| !n.is_empty()) else {
        return OsString::from(FALLBACK_ARCHIVE_NAME);
    };
    let path = Path::new(name);
    let (Some(stem), Some(ext)) = (path.file_stem(), path.extension()) else {
        return name.to_os_string();
    };
    if is_ext_in(ext, COMPOUND_TAR_EXTS) {
        if stem.eq_ignore_ascii_case(OsStr::new(".tar")) {
            return name.to_os_string();
        }
        let inner = Path::new(stem);
        if let (Some(inner_stem), Some(inner_ext)) = (inner.file_stem(), inner.extension())
            && inner_ext.eq_ignore_ascii_case(OsStr::new("tar"))
            && is_usable_stem(inner_stem)
        {
            return inner_stem.to_os_string();
        }
    }
    if is_ext_in(ext, SIMPLE_ARCHIVE_EXTS) && is_usable_stem(stem) {
        return stem.to_os_string();
    }
    name.to_os_string()
}

/// Picks a non-existing sibling path in `parent` using `foo` -> `foo (2)` -> `foo (3)`…
/// numbering, checking `symlink_metadata` so dangling symlinks are never clobbered.
pub(crate) fn unique_child_path(parent: &Path, desired_name: &OsStr) -> PathBuf {
    unique_sibling_path(parent, desired_name)
}

/// Derives the default output archive filename for `sources` and `format`.
///
/// - Single regular file: strips compound/single extension via [`names::split_name`] and appends
///   `format.extension()`.
/// - Single directory: preserves the full folder name (including dots such as `v1.2`) and appends
///   `format.extension()`.
/// - Multiple (or zero) sources: uses the deepest common parent folder name (fallback `"archive"`)
///   and appends `format.extension()`.
pub(crate) fn default_archive_name(sources: &[PathBuf], format: WriteFormat) -> OsString {
    let base = if let [single] = sources {
        let leaf = single
            .file_name()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| OsStr::new(FALLBACK_ARCHIVE_NAME));
        let is_dir = fs::symlink_metadata(single).is_ok_and(|meta| meta.is_dir());
        if is_dir {
            leaf.to_os_string()
        } else {
            names::split_name(leaf)
                .map_or_else(|| leaf.to_os_string(), |parts| parts.stem.to_os_string())
        }
    } else {
        common_parent_name(sources).unwrap_or_else(|| OsString::from(FALLBACK_ARCHIVE_NAME))
    };
    append_extension(base, format.extension())
}

/// Picks a non-existing archive path in `parent`, preserving compound `.tar.<ext>` extensions
/// when numbering collisions (`backup.tar.gz` -> `backup (2).tar.gz`).
pub(crate) fn unique_archive_destination(parent: &Path, base_name: &OsStr) -> PathBuf {
    unique_sibling_path(parent, base_name)
}

/// Plans smart "Extract Here" placement matching Ark/Nautilus conventions:
///
/// - Exactly one top-level entry (folder, file, or single-compressed stream): extract directly
///   into `parent_dir` without wrapping in an extra folder.
/// - Zero or multiple top-level entries: extract into a unique subfolder named after
///   [`archive_stem`] inside `parent_dir`.
pub(crate) fn plan_extract_here(index: &ArchiveIndex, parent_dir: &Path) -> ExtractHerePlan {
    let top_level = index.top_level_entries();
    if top_level.len() == 1
        && let Some(only) = top_level.into_iter().next()
    {
        return ExtractHerePlan {
            target_dir: parent_dir.to_path_buf(),
            create_subfolder: false,
            expected_reveal_names: vec![only.name],
        };
    }

    let stem = archive_stem(index.archive_path());
    let target_dir = unique_child_path(parent_dir, &stem);
    let subfolder_name = target_dir.file_name().map_or_else(
        || stem.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    ExtractHerePlan {
        target_dir,
        create_subfolder: true,
        expected_reveal_names: vec![subfolder_name],
    }
}

fn unique_sibling_path(parent: &Path, base_name: &OsStr) -> PathBuf {
    let base = if base_name.is_empty() {
        OsStr::new(FALLBACK_ARCHIVE_NAME)
    } else {
        base_name
    };
    let initial = parent.join(base);
    if is_absent_no_follow(&initial) {
        return initial;
    }
    for index in 2..=MAX_COLLISION_ATTEMPTS {
        let candidate = parent.join(names::numbered(base, index));
        if is_absent_no_follow(&candidate) {
            return candidate;
        }
    }
    parent.join(names::numbered(base, MAX_COLLISION_ATTEMPTS + 1))
}

fn is_absent_no_follow(path: &Path) -> bool {
    matches!(
        fs::symlink_metadata(path),
        Err(err) if err.kind() == io::ErrorKind::NotFound
    )
}

fn is_ext_in(ext: &OsStr, allowed: &[&str]) -> bool {
    allowed
        .iter()
        .any(|candidate| ext.eq_ignore_ascii_case(OsStr::new(candidate)))
}

fn is_usable_stem(stem: &OsStr) -> bool {
    !stem.is_empty() && stem != OsStr::new(".") && stem != OsStr::new("..")
}

fn common_parent_name(sources: &[PathBuf]) -> Option<OsString> {
    let mut iter = sources.iter();
    let first = iter.next()?.parent()?;
    let mut prefix: Vec<Component<'_>> = first.components().collect();
    for source in iter {
        let parent = source.parent()?;
        let shared_len = prefix
            .iter()
            .zip(parent.components())
            .take_while(|(a, b)| **a == *b)
            .count();
        prefix.truncate(shared_len);
        if prefix.is_empty() {
            return None;
        }
    }
    match prefix.last()? {
        Component::Normal(name) if !name.is_empty() => Some((*name).to_os_string()),
        _ => None,
    }
}

fn append_extension(mut base: OsString, ext: &str) -> OsString {
    base.push(ext);
    base
}
