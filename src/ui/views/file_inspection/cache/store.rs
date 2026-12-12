//! Bounded LRU entry storage and byte-budget accounting for the inspection cache.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Instant;

use crate::service::file_inspection::Source;

use super::super::{COMPACT_FACTOR, COMPACT_MIN_LEN, Snapshot, State};

/// Resident cache record for one [`Source`].
///
/// `bytes` and `lru_seq` remain private to this module so [`LruStore`] enforces
/// total byte-budget accounting and LRU clock monotonicity by construction.
pub(super) struct CacheEntry {
    pub(super) snapshot: Snapshot,
    bytes: usize,
    lru_seq: u64,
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
            lru_seq: 0,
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

/// Amortized O(1) LRU entry map with invariant-preserving encoded thumbnail byte accounting.
#[derive(Default)]
pub(super) struct LruStore {
    entries: HashMap<Source, CacheEntry>,
    lru: VecDeque<(u64, Source)>,
    lru_clock: u64,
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
        self.lru.clear();
        self.bytes = 0;
    }

    pub(super) fn touch_lru(&mut self, source: &Source) {
        let Some(entry) = self.entries.get_mut(source) else {
            return;
        };
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let seq = self.lru_clock;
        entry.lru_seq = seq;
        self.lru.push_back((seq, source.clone()));
        let limit = self.entries.len().max(COMPACT_MIN_LEN) * COMPACT_FACTOR;
        if self.lru.len() > limit {
            self.lru.retain(|(recorded, key)| {
                self.entries
                    .get(key)
                    .is_some_and(|existing| existing.lru_seq == *recorded)
            });
        }
    }

    /// Evicts oldest unpinned entries (including unstarted unwatched pending jobs)
    /// in amortized O(1) time per insertion so rapid scrolling never exceeds `capacity`.
    ///
    /// Pinned tokens (currently running jobs or actively subscribed on-screen views)
    /// are dropped from the eviction queue while pinned and re-inserted via `touch_lru`
    /// as soon as they finish running or unmount.
    pub(super) fn trim(
        &mut self,
        capacity: usize,
        byte_budget: usize,
        protect: Option<&Source>,
        is_pinned: impl Fn(&Source) -> bool,
        mut on_evict: impl FnMut(&Source),
    ) {
        let mut protected_token: Option<(u64, Source)> = None;
        while self.entries.len() > capacity || self.bytes > byte_budget {
            let Some((seq, key)) = self.lru.pop_front() else {
                break;
            };
            let is_current = self
                .entries
                .get(&key)
                .is_some_and(|entry| entry.lru_seq == seq);
            if !is_current {
                continue;
            }
            if protect.is_some_and(|p| p == &key) {
                protected_token = Some((seq, key));
                continue;
            }
            if is_pinned(&key) {
                continue;
            }
            if let Some(removed) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(removed.bytes);
            }
            on_evict(&key);
        }
        if let Some(token) = protected_token {
            self.lru.push_back(token);
        }
    }
}
