//! Ordered sibling list, cached metadata labels, batch reconciliation, and cursor helpers.

#[cfg(test)]
mod tests;

use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use gds::service::image::source::Format;

use crate::shared::{
    format::format_byte_size,
    natural_sort,
    sort::{CatalogSort, CatalogSortDirection, CatalogSortKey},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogEntryMeta {
    pub bytes: Option<u64>,
    pub modified: Option<SystemTime>,
    pub display_name: Arc<str>,
    pub subtitle: Arc<str>,
}

impl CatalogEntryMeta {
    /// Builds entry metadata with pre-formatted filmstrip title and `"Format · Size"` subtitle.
    pub fn new(path: &Path, bytes: Option<u64>, modified: Option<SystemTime>) -> Self {
        let display_name: Arc<str> = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
            .into();
        let subtitle: Arc<str> = format_subtitle(path, bytes).into();
        Self {
            bytes,
            modified,
            display_name,
            subtitle,
        }
    }
}

fn format_subtitle(path: &Path, bytes: Option<u64>) -> String {
    let format_label = Format::from_path(path)
        .map(|fmt| fmt.label().to_owned())
        .unwrap_or_else(|| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_uppercase())
                .unwrap_or_default()
        });
    let size_label = bytes.map(format_byte_size);
    match (format_label.is_empty(), size_label) {
        (false, Some(size)) => format!("{format_label} · {size}"),
        (false, None) => format_label,
        (true, Some(size)) => size,
        (true, None) => String::new(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub path: PathBuf,
    pub meta: CatalogEntryMeta,
}

impl CatalogEntry {
    pub fn new(path: PathBuf, meta: CatalogEntryMeta) -> Self {
        Self { path, meta }
    }
}

/// Total deterministic comparator ordering catalog entries under `sort`.
/// Entries with missing metadata (`None`) sort after populated entries regardless of direction.
pub fn compare_entries(a: &CatalogEntry, b: &CatalogEntry, sort: CatalogSort) -> Ordering {
    let name_ord = || natural_sort::compare_paths(&a.path, &b.path);
    let primary = match sort.key {
        CatalogSortKey::Name => match sort.direction {
            CatalogSortDirection::Ascending => name_ord(),
            CatalogSortDirection::Descending => name_ord().reverse(),
        },
        CatalogSortKey::Modified => {
            compare_optional(a.meta.modified, b.meta.modified, sort.direction)
        }
        CatalogSortKey::Size => compare_optional(a.meta.bytes, b.meta.bytes, sort.direction),
    };
    primary.then_with(name_ord)
}

fn compare_optional<T: Ord>(
    a: Option<T>,
    b: Option<T>,
    direction: CatalogSortDirection,
) -> Ordering {
    match (a, b) {
        (Some(lhs), Some(rhs)) => match direction {
            CatalogSortDirection::Ascending => lhs.cmp(&rhs),
            CatalogSortDirection::Descending => rhs.cmp(&lhs),
        },
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogState {
    pub directory: Option<PathBuf>,
    pub entries: Vec<CatalogEntry>,
    pub current_index: Option<usize>,
    pub sort: CatalogSort,
}

impl CatalogState {
    pub fn set_sort(&mut self, sort: CatalogSort) -> bool {
        if self.sort == sort {
            return false;
        }
        self.sort = sort;
        self.resort_preserving_current();
        true
    }

    pub fn resort_preserving_current(&mut self) {
        let active = self.current_path().cloned();
        let sort = self.sort;
        self.entries.sort_by(|a, b| compare_entries(a, b, sort));
        if let Some(active) = active {
            self.current_index = self.find_index(&active);
        }
    }

    /// Inserts a newly observed image entry or updates an existing entry's metadata,
    /// re-sorting while preserving the currently selected path.
    pub fn upsert_entry(&mut self, entry: CatalogEntry) -> bool {
        if let Some(pos) = self.find_index(&entry.path) {
            if self.entries[pos] == entry {
                return false;
            }
            self.entries[pos] = entry;
        } else {
            self.entries.push(entry);
        }
        self.resort_preserving_current();
        true
    }

    /// Applies a batch of upserts (`Some`) and removals (`None`), re-sorting at most once
    /// while preserving the active selection.
    pub fn apply_delta(&mut self, updates: Vec<(PathBuf, Option<CatalogEntry>)>) -> bool {
        if updates.is_empty() {
            return false;
        }
        let active_path = self.current_path().cloned();
        let active_idx_before = self.current_index;
        let mut changed = false;
        let mut needs_sort = false;

        for (path, inspected) in updates {
            match inspected {
                Some(entry) => {
                    if let Some(pos) = self.find_index(&entry.path) {
                        if self.entries[pos] != entry {
                            self.entries[pos] = entry;
                            changed = true;
                            needs_sort = true;
                        }
                    } else {
                        self.entries.push(entry);
                        changed = true;
                        needs_sort = true;
                    }
                }
                None => {
                    if let Some(pos) = self.find_index(&path) {
                        self.entries.remove(pos);
                        changed = true;
                    }
                }
            }
        }

        if !changed {
            return false;
        }
        if needs_sort {
            let sort = self.sort;
            self.entries.sort_by(|a, b| compare_entries(a, b, sort));
        }
        if self.entries.is_empty() {
            self.current_index = None;
        } else if let Some(active) = active_path {
            self.current_index = self
                .find_index(&active)
                .or_else(|| active_idx_before.map(|idx| idx.min(self.entries.len() - 1)));
        }
        true
    }

    pub fn position_display(&self) -> Option<(usize, usize)> {
        let index = self.current_index?;
        (!self.entries.is_empty()).then_some((index + 1, self.entries.len()))
    }

    pub fn entry_at(&self, index: usize) -> Option<&CatalogEntry> {
        self.entries.get(index)
    }

    pub fn meta_at(&self, index: usize) -> Option<&CatalogEntryMeta> {
        self.entries.get(index).map(|entry| &entry.meta)
    }

    pub fn meta_for_path(&self, target: &Path) -> Option<&CatalogEntryMeta> {
        let idx = self.find_index(target)?;
        self.meta_at(idx)
    }

    pub fn current_path(&self) -> Option<&PathBuf> {
        let idx = self.current_index?;
        self.entry_at(idx).map(|entry| &entry.path)
    }

    pub fn select_path(&mut self, target: &Path) -> bool {
        if let Some(idx) = self.find_index(target) {
            self.current_index = Some(idx);
            true
        } else {
            false
        }
    }

    pub fn can_step_prev(&self) -> bool {
        self.current_index
            .is_some_and(|idx| idx < self.entries.len())
            && self.entries.len() > 1
    }

    pub fn can_step_next(&self) -> bool {
        self.current_index
            .is_some_and(|idx| idx < self.entries.len())
            && self.entries.len() > 1
    }

    pub fn peek_prev(&self) -> Option<PathBuf> {
        let current = self.current_index.filter(|&idx| idx < self.entries.len())?;
        if self.entries.len() <= 1 {
            return None;
        }
        let prev = if current == 0 {
            self.entries.len() - 1
        } else {
            current - 1
        };
        self.entries.get(prev).map(|entry| entry.path.clone())
    }

    pub fn peek_next(&self) -> Option<PathBuf> {
        let current = self.current_index.filter(|&idx| idx < self.entries.len())?;
        if self.entries.len() <= 1 {
            return None;
        }
        let next = (current + 1) % self.entries.len();
        self.entries.get(next).map(|entry| entry.path.clone())
    }

    pub fn first(&self) -> Option<PathBuf> {
        self.entries.first().map(|entry| entry.path.clone())
    }

    pub fn last(&self) -> Option<PathBuf> {
        self.entries.last().map(|entry| entry.path.clone())
    }

    /// Returns a contiguous slice starting at `offset` clamped around `current_index` without padding empty slots.
    pub fn visible_window(&self, capacity: usize) -> (usize, &[CatalogEntry]) {
        let len = self.entries.len();
        if len == 0 || capacity == 0 {
            return (0, &[]);
        }
        let show = len.min(capacity);
        let cur = self.current_index.filter(|&i| i < len).unwrap_or(0);
        let half = show / 2;
        let max_start = len - show;
        let start = cur.saturating_sub(half).min(max_start);
        (start, &self.entries[start..start + show])
    }

    pub fn rename_path(&mut self, old: &Path, new_path: PathBuf, new_meta: CatalogEntryMeta) {
        let Some(pos) = self.find_index(old) else {
            return;
        };
        let was_current = self.current_index == Some(pos);
        let active = if was_current {
            Some(new_path.clone())
        } else {
            self.current_path().cloned()
        };
        self.entries[pos] = CatalogEntry::new(new_path, new_meta);
        let sort = self.sort;
        self.entries.sort_by(|a, b| compare_entries(a, b, sort));
        self.current_index = active.as_deref().and_then(|path| self.find_index(path));
    }

    /// Synchronously updates an entry's cached size, mtime, and formatted subtitle after save/commit.
    pub fn update_entry_meta(
        &mut self,
        path: &Path,
        byte_len: u64,
        modified: Option<SystemTime>,
    ) -> bool {
        let Some(pos) = self.find_index(path) else {
            return false;
        };
        let entry = &mut self.entries[pos];
        let next_modified = modified.or(entry.meta.modified);
        entry.meta = CatalogEntryMeta::new(&entry.path, Some(byte_len), next_modified);
        if self.sort.key != CatalogSortKey::Name {
            self.resort_preserving_current();
        }
        true
    }

    pub fn remove_path(&mut self, removed: &Path) -> Option<PathBuf> {
        let pos = self.find_index(removed)?;
        self.entries.remove(pos);
        if self.entries.is_empty() {
            self.current_index = None;
            return None;
        }
        let next_idx = pos.min(self.entries.len() - 1);
        match self.current_index {
            Some(cur) if cur == pos => self.current_index = Some(next_idx),
            Some(cur) if cur > pos => self.current_index = Some(cur - 1),
            Some(_) | None => {}
        }
        self.entries.get(next_idx).map(|entry| entry.path.clone())
    }

    fn find_index(&self, target: &Path) -> Option<usize> {
        self.entries.iter().position(|entry| entry.path == target)
    }
}
