//! Cancellable sibling/folder directory enumeration and single-entry metadata inspection.

#[cfg(test)]
mod tests;

use std::{fs, io, path::Path};

use gds::service::image::source::Format;
use tokio_util::sync::CancellationToken;

use crate::shared::sort::CatalogSort;

use super::model::{CatalogEntry, CatalogEntryMeta, CatalogState, compare_entries};

type FileId = (u64, u64);

struct ScannedEntry {
    id: Option<FileId>,
    is_symlink: bool,
    entry: CatalogEntry,
}

fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

fn normalize_parent_dir(target: &Path) -> Option<&Path> {
    target.parent().map(|parent| {
        if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        }
    })
}

/// Scans `target`'s parent directory for supported sibling images sorted naturally.
///
/// # Errors
/// Returns an I/O error if reading the parent directory fails or if `cancel` is triggered
/// (`io::ErrorKind::Interrupted`).
#[cfg(test)]
pub fn scan_siblings(target: &Path, cancel: &CancellationToken) -> io::Result<CatalogState> {
    scan_siblings_with_sort(target, CatalogSort::default(), cancel)
}

/// Scans `target`'s parent directory for supported sibling images ordered by `sort`.
///
/// # Errors
/// Returns an I/O error if reading the parent directory fails or if `cancel` is triggered
/// (`io::ErrorKind::Interrupted`).
pub fn scan_siblings_with_sort(
    target: &Path,
    sort: CatalogSort,
    cancel: &CancellationToken,
) -> io::Result<CatalogState> {
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }

    let Some(dir) = normalize_parent_dir(target) else {
        let meta = read_file_meta(target);
        return Ok(CatalogState {
            directory: None,
            entries: vec![CatalogEntry::new(target.to_path_buf(), meta)],
            current_index: Some(0),
            sort,
        });
    };

    let target_id = file_id(target);
    let mut items = scan_directory(dir, sort, cancel)?;

    let current_index = find_target_index(&items, target, target_id).or_else(|| {
        if target.is_file() {
            let (id, meta, is_symlink) = inspect_target(target);
            items.push(ScannedEntry {
                id,
                is_symlink,
                entry: CatalogEntry::new(target.to_path_buf(), meta),
            });
            items.sort_by(|a, b| compare_entries(&a.entry, &b.entry, sort));
            find_target_index(&items, target, id)
        } else {
            None
        }
    });

    let entries = items.into_iter().map(|item| item.entry).collect();

    Ok(CatalogState {
        directory: Some(dir.to_path_buf()),
        entries,
        current_index,
        sort,
    })
}

/// Scans `dir` for supported images sorted naturally, selecting the first entry when non-empty.
///
/// # Errors
/// Returns an I/O error if reading `dir` fails or if `cancel` is triggered
/// (`io::ErrorKind::Interrupted`).
#[cfg(test)]
pub fn scan_folder(dir: &Path, cancel: &CancellationToken) -> io::Result<CatalogState> {
    scan_folder_with_sort(dir, CatalogSort::default(), cancel)
}

/// Scans `dir` for supported images ordered by `sort`, selecting the first entry when non-empty.
///
/// # Errors
/// Returns an I/O error if reading `dir` fails or if `cancel` is triggered
/// (`io::ErrorKind::Interrupted`).
pub fn scan_folder_with_sort(
    dir: &Path,
    sort: CatalogSort,
    cancel: &CancellationToken,
) -> io::Result<CatalogState> {
    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }
    let entries: Vec<CatalogEntry> = scan_directory(dir, sort, cancel)?
        .into_iter()
        .map(|item| item.entry)
        .collect();
    let current_index = (!entries.is_empty()).then_some(0);
    Ok(CatalogState {
        directory: Some(dir.to_path_buf()),
        entries,
        current_index,
        sort,
    })
}

/// Inspects a single path for incremental watch reconciliation, returning `None` if removed,
/// non-file, or unsupported format.
pub fn inspect_entry(path: &Path) -> Option<CatalogEntry> {
    Format::from_path(path)?;
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(CatalogEntry::new(
        path.to_path_buf(),
        CatalogEntryMeta::new(path, Some(meta.len()), meta.modified().ok()),
    ))
}

/// Returns `true` when the final path component is a hidden dotfile (name starting with `.`).
pub(super) fn is_hidden_path(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

fn scan_directory(
    dir: &Path,
    sort: CatalogSort,
    cancel: &CancellationToken,
) -> io::Result<Vec<ScannedEntry>> {
    let mut items: Vec<ScannedEntry> = Vec::new();
    for item in fs::read_dir(dir)? {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let Ok(entry) = item else {
            continue;
        };
        let path = entry.path();
        if is_hidden_path(&path) || Format::from_path(&path).is_none() {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_symlink = ft.is_symlink();
        let (entry_id, meta) = if is_symlink {
            let Ok(m) = fs::metadata(&path) else {
                continue;
            };
            if !m.is_file() {
                continue;
            }
            (
                metadata_file_id(&m),
                CatalogEntryMeta::new(&path, Some(m.len()), m.modified().ok()),
            )
        } else if ft.is_file() {
            match entry.metadata() {
                Ok(m) => (
                    metadata_file_id(&m),
                    CatalogEntryMeta::new(&path, Some(m.len()), m.modified().ok()),
                ),
                Err(_) => (None, CatalogEntryMeta::new(&path, None, None)),
            }
        } else {
            continue;
        };
        items.push(ScannedEntry {
            id: entry_id,
            is_symlink,
            entry: CatalogEntry::new(path, meta),
        });
    }

    if cancel.is_cancelled() {
        return Err(cancelled_error());
    }

    items.sort_by(|a, b| compare_entries(&a.entry, &b.entry, sort));
    Ok(items)
}

fn find_target_index(
    items: &[ScannedEntry],
    target: &Path,
    target_id: Option<FileId>,
) -> Option<usize> {
    // Prefer exact path and lexically normalized component matches before `(dev, ino)` ties,
    // and prefer non-symlink regular files when resolving `(dev, ino)` aliases.
    items
        .iter()
        .position(|item| item.entry.path == target)
        .or_else(|| {
            items
                .iter()
                .position(|item| item.entry.path.components().eq(target.components()))
        })
        .or_else(|| {
            target_id.and_then(|tid| {
                items
                    .iter()
                    .position(|item| !item.is_symlink && item.id == Some(tid))
            })
        })
        .or_else(|| target_id.and_then(|tid| items.iter().position(|item| item.id == Some(tid))))
}

fn metadata_file_id(metadata: &fs::Metadata) -> Option<FileId> {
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

fn file_id(path: &Path) -> Option<FileId> {
    fs::metadata(path).ok().and_then(|m| metadata_file_id(&m))
}

fn inspect_target(path: &Path) -> (Option<FileId>, CatalogEntryMeta, bool) {
    let is_symlink = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    match fs::metadata(path) {
        Ok(m) => (
            metadata_file_id(&m),
            CatalogEntryMeta::new(path, Some(m.len()), m.modified().ok()),
            is_symlink,
        ),
        Err(_) => (None, CatalogEntryMeta::new(path, None, None), is_symlink),
    }
}

fn read_file_meta(path: &Path) -> CatalogEntryMeta {
    fs::metadata(path)
        .ok()
        .map(|m| CatalogEntryMeta::new(path, Some(m.len()), m.modified().ok()))
        .unwrap_or_else(|| CatalogEntryMeta::new(path, None, None))
}
