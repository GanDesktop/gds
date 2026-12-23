//! Cached file clipboard contents for commands, the footer, cut appearance, and unfocused fallback.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{Error, Mode, Payload, Snapshot, UriSnapshot, ops::ClipboardSnapshot};

/// Structured capabilities decoded from a platform clipboard MIME offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OfferContents {
    pub(super) snapshot: Option<Arc<Snapshot>>,
    pub(super) uri_snapshot: Option<Arc<UriSnapshot>>,
    pub(super) remote_copy: bool,
    pub(super) portal_transfer: bool,
}

impl OfferContents {
    fn can_paste(&self) -> bool {
        self.snapshot.is_some() || self.remote_copy || self.portal_transfer
    }
}

/// Decoded platform clipboard probe inputs converted into a [`ProbedOffer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OfferProbe {
    pub(super) snapshot: Option<Snapshot>,
    pub(super) uri_snapshot: Option<UriSnapshot>,
    pub(super) remote_copy: bool,
    pub(super) portal_transfer: bool,
}

/// Typed outcome of inspecting a platform clipboard offer without consuming portal files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProbedOffer {
    Empty,
    Available(OfferContents),
}

impl From<OfferProbe> for ProbedOffer {
    fn from(probe: OfferProbe) -> Self {
        let OfferProbe {
            snapshot,
            uri_snapshot,
            remote_copy,
            portal_transfer,
        } = probe;
        if snapshot.is_none() && uri_snapshot.is_none() && !remote_copy && !portal_transfer {
            Self::Empty
        } else {
            Self::Available(OfferContents {
                snapshot: snapshot.map(Arc::new),
                uri_snapshot: uri_snapshot.map(Arc::new),
                remote_copy,
                portal_transfer,
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FallbackPayload {
    Local(Arc<Snapshot>),
    Uris {
        snapshot: Arc<UriSnapshot>,
        copyable: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum CacheEntry {
    #[default]
    Empty,
    Platform(OfferContents),
    LocalFallback {
        payload: FallbackPayload,
        baseline_revision: Option<u64>,
    },
}

/// Whether a cached clipboard snapshot is platform-backed or an in-process fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CacheOrigin {
    Platform,
    LocalFallback(Option<u64>),
}

/// Snapshot currently held by [`Cache`] along with its kind-specific metadata and origin.
pub(super) struct CachedEntry<S: ClipboardSnapshot> {
    pub(super) snapshot: Arc<S>,
    pub(super) meta: S::Meta,
    pub(super) origin: CacheOrigin,
}

#[derive(Default)]
pub(super) struct Cache {
    entry: CacheEntry,
    cut_paths: HashSet<PathBuf>,
    cut_uris: HashSet<String>,
    generation: u64,
    refreshing: bool,
}

impl Cache {
    pub(super) fn current(&self) -> Option<Arc<Snapshot>> {
        self.local_entry().map(|entry| entry.snapshot)
    }

    pub(super) fn current_uris(&self) -> Option<Arc<UriSnapshot>> {
        self.uri_entry().map(|entry| entry.snapshot)
    }

    pub(super) fn can_paste(&self) -> bool {
        match &self.entry {
            CacheEntry::Empty => false,
            CacheEntry::Platform(contents) => contents.can_paste(),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(_),
                ..
            } => true,
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { copyable, .. },
                ..
            } => *copyable,
        }
    }

    pub(super) fn is_cut(&self, path: &Path) -> bool {
        self.cut_paths.contains(path)
    }

    pub(super) fn is_cut_uri(&self, uri: &str) -> bool {
        self.cut_uris.contains(uri)
    }

    pub(super) fn is_local_fallback(&self) -> bool {
        matches!(self.entry, CacheEntry::LocalFallback { .. })
    }

    pub(super) fn fallback_revision(&self) -> Option<u64> {
        match self.entry {
            CacheEntry::LocalFallback {
                baseline_revision, ..
            } => baseline_revision,
            CacheEntry::Empty | CacheEntry::Platform(_) => None,
        }
    }

    pub(super) fn fallback_matches_platform(&self, observed_revision: Option<u64>) -> bool {
        matches!(
            self.entry,
            CacheEntry::LocalFallback {
                baseline_revision,
                ..
            } if baseline_revision == observed_revision
        )
    }

    pub(super) fn fallback_payload(&self) -> Payload {
        match &self.entry {
            CacheEntry::Empty => Payload::Empty,
            CacheEntry::Platform(contents) => match (&contents.snapshot, &contents.uri_snapshot) {
                (Some(snapshot), _) => Payload::Local((**snapshot).clone()),
                (None, Some(uri_snapshot)) => Payload::Uris((**uri_snapshot).clone()),
                (None, None) => Payload::Empty,
            },
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(snapshot),
                ..
            } => Payload::Local((**snapshot).clone()),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { snapshot, .. },
                ..
            } => Payload::Uris((**snapshot).clone()),
        }
    }

    pub(super) fn record_write(&mut self, written: &Snapshot) {
        self.set_entry(CacheEntry::Platform(OfferContents {
            snapshot: Some(Arc::new(written.clone())),
            uri_snapshot: None,
            remote_copy: false,
            portal_transfer: false,
        }));
    }

    pub(super) fn record_uri_write(&mut self, written: &UriSnapshot, copyable: bool) {
        if copyable {
            self.set_entry(CacheEntry::Platform(OfferContents {
                snapshot: None,
                uri_snapshot: Some(Arc::new(written.clone())),
                remote_copy: true,
                portal_transfer: false,
            }));
        } else {
            self.set_entry(CacheEntry::Empty);
        }
    }

    pub(super) fn record_local_write(
        &mut self,
        written: &Snapshot,
        baseline_revision: Option<u64>,
    ) {
        self.set_entry(CacheEntry::LocalFallback {
            payload: FallbackPayload::Local(Arc::new(written.clone())),
            baseline_revision,
        });
    }

    pub(super) fn record_local_uri_write(
        &mut self,
        written: &UriSnapshot,
        copyable: bool,
        baseline_revision: Option<u64>,
    ) {
        self.set_entry(CacheEntry::LocalFallback {
            payload: FallbackPayload::Uris {
                snapshot: Arc::new(written.clone()),
                copyable,
            },
            baseline_revision,
        });
    }

    pub(super) fn clear(&mut self) {
        self.set_entry(CacheEntry::Empty);
    }

    pub(super) fn local_entry(&self) -> Option<CachedEntry<Snapshot>> {
        match &self.entry {
            CacheEntry::Platform(OfferContents {
                snapshot: Some(current),
                ..
            }) => Some(CachedEntry {
                snapshot: current.clone(),
                meta: (),
                origin: CacheOrigin::Platform,
            }),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(current),
                baseline_revision,
            } => Some(CachedEntry {
                snapshot: current.clone(),
                meta: (),
                origin: CacheOrigin::LocalFallback(*baseline_revision),
            }),
            _ => None,
        }
    }

    pub(super) fn uri_entry(&self) -> Option<CachedEntry<UriSnapshot>> {
        match &self.entry {
            CacheEntry::Platform(OfferContents {
                uri_snapshot: Some(current),
                remote_copy,
                ..
            }) => Some(CachedEntry {
                snapshot: current.clone(),
                meta: *remote_copy,
                origin: CacheOrigin::Platform,
            }),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { snapshot, copyable },
                baseline_revision,
            } => Some(CachedEntry {
                snapshot: snapshot.clone(),
                meta: *copyable,
                origin: CacheOrigin::LocalFallback(*baseline_revision),
            }),
            _ => None,
        }
    }

    fn set_entry(&mut self, entry: CacheEntry) {
        self.generation = self.generation.wrapping_add(1);
        self.refreshing = false;
        self.entry = entry;
        self.cut_paths = cut_set(self.current().as_deref());
        self.cut_uris = cut_set(self.current_uris().as_deref());
    }

    pub(super) fn note_pasted_snapshot<S: ClipboardSnapshot>(
        &mut self,
        pasted: &S,
        succeeded: &[S::Item],
    ) {
        let Some(CachedEntry {
            snapshot: current,
            meta,
            origin,
        }) = S::cached_entry(self)
        else {
            return;
        };
        if current.mode() != Mode::Cut || current.identity() != pasted.identity() {
            return;
        }
        let completed: HashSet<&S::Item> = succeeded.iter().collect();
        let mut remaining = current.as_ref().clone();
        remaining
            .items_mut()
            .retain(|item| !completed.contains(item));
        if remaining.items().len() != current.items().len() {
            if remaining.items().is_empty() {
                self.clear();
            } else {
                S::store(self, &remaining, meta, origin);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn note_uris_pasted(&mut self, pasted: &UriSnapshot, succeeded: &[String]) {
        self.note_pasted_snapshot(pasted, succeeded);
    }

    pub(super) fn begin_refresh(&mut self) -> Option<u64> {
        if self.refreshing {
            return None;
        }
        self.refreshing = true;
        Some(self.generation)
    }

    pub(super) fn finish_refresh_unchanged(&mut self, generation: u64) {
        if generation == self.generation {
            self.refreshing = false;
        }
    }

    /// Older reads cannot replace a newer copy, cut, or cancellation. Read
    /// errors retain the last known contents instead of pretending it is empty.
    pub(super) fn reconcile(
        &mut self,
        generation: u64,
        probed: Result<ProbedOffer, Error>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.refreshing = false;
        let Ok(probed) = probed else {
            return false;
        };
        let next_entry = match probed {
            ProbedOffer::Empty => CacheEntry::Empty,
            ProbedOffer::Available(contents) => CacheEntry::Platform(contents),
        };
        if self.entry == next_entry {
            return false;
        }
        self.set_entry(next_entry);
        true
    }
}

fn cut_set<S: ClipboardSnapshot>(snapshot: Option<&S>) -> HashSet<S::Item> {
    snapshot
        .filter(|snap| snap.mode() == Mode::Cut)
        .map(|snap| snap.items().iter().cloned().collect())
        .unwrap_or_default()
}
