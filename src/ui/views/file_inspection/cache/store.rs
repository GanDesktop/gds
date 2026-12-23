//! Bounded LRU entry storage and byte-budget accounting for the inspection cache.

use std::path::Path;
use std::time::Instant;

use hashlink::LinkedHashMap;

use crate::service::file_inspection::Source;

use super::super::{Snapshot, State};

/// Resident cache record for one [`Source`].
///
/// `bytes` remains private to this module so [`LruStore`] enforces
/// total byte-budget accounting by construction.
pub(super) struct CacheEntry {
    pub(super) snapshot: Snapshot,
    bytes: usize,
    pub(super) unwatched_thumb_requested: bool,
    pub(super) transient_meta_retries: u8,
    pub(super) transient_thumb_retries: u8,
    pub(super) meta_retry_after: Option<Instant>,
    pub(super) thumb_retry_after: Option<Instant>,
}

impl CacheEntry {
    fn empty() -> Self {
        Self {
            snapshot: Snapshot::default(),
            bytes: 0,
            unwatched_thumb_requested: false,
            transient_meta_retries: 0,
            transient_thumb_retries: 0,
            meta_retry_after: None,
            thumb_retry_after: None,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self.snapshot.metadata, State::NotRequested)
            && matches!(self.snapshot.thumbnail, State::NotRequested)
    }
}

/// Scoped mutable handle to a resident [`CacheEntry`] that keeps [`LruStore`] byte accounting in sync.
pub(super) struct EntryMut<'a> {
    entry: &'a mut CacheEntry,
    total_bytes: &'a mut usize,
}

impl EntryMut<'_> {
    pub(super) fn entry_mut(&mut self) -> &mut CacheEntry {
        self.entry
    }

    pub(super) fn set_bytes(&mut self, next_bytes: usize) {
        let old_bytes = std::mem::replace(&mut self.entry.bytes, next_bytes);
        *self.total_bytes = self
            .total_bytes
            .saturating_sub(old_bytes)
            .saturating_add(next_bytes);
    }
}

/// O(1) zero-clone LRU entry map with invariant-preserving encoded thumbnail byte accounting.
#[derive(Default)]
pub(super) struct LruStore {
    entries: LinkedHashMap<Source, CacheEntry>,
    bytes: usize,
}

impl LruStore {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(super) fn contains(&self, source: &Source) -> bool {
        self.entries.contains_key(source)
    }

    pub(super) fn get(&self, source: &Source) -> Option<&CacheEntry> {
        self.entries.get(source)
    }

    pub(super) fn get_mut(&mut self, source: &Source) -> Option<EntryMut<'_>> {
        let entry = self.entries.get_mut(source)?;
        Some(EntryMut {
            entry,
            total_bytes: &mut self.bytes,
        })
    }

    pub(super) fn get_or_insert_mut(&mut self, source: &Source) -> EntryMut<'_> {
        let entry = self
            .entries
            .entry(source.clone())
            .or_insert_with(CacheEntry::empty);
        EntryMut {
            entry,
            total_bytes: &mut self.bytes,
        }
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &Source> {
        self.entries.keys()
    }

    pub(super) fn remove(&mut self, source: &Source) {
        if let Some(removed) = self.entries.remove(source) {
            self.bytes = self.bytes.saturating_sub(removed.bytes);
        }
    }

    pub(super) fn remove_path(&mut self, path: &Path) {
        let total_bytes = &mut self.bytes;
        self.entries.retain(|source, entry| {
            if source.path == path {
                *total_bytes = total_bytes.saturating_sub(entry.bytes);
                false
            } else {
                true
            }
        });
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub(super) fn touch_lru(&mut self, source: &Source) {
        self.entries.to_back(source);
    }

    /// Evicts oldest unpinned entries (including unstarted unwatched pending jobs)
    /// so rapid scrolling never exceeds `capacity` or `byte_budget`.
    pub(super) fn trim(
        &mut self,
        capacity: usize,
        byte_budget: usize,
        protect: Option<&Source>,
        is_pinned: impl Fn(&Source) -> bool,
        mut on_evict: impl FnMut(&Source),
    ) {
        if let Some(key) = protect {
            self.entries.to_back(key);
        }
        while self.entries.len() > capacity || self.bytes > byte_budget {
            let victim = self
                .entries
                .keys()
                .find(|key| protect != Some(*key) && !is_pinned(key))
                .cloned();
            let Some(key) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(removed.bytes);
            }
            on_evict(&key);
        }
    }
}
