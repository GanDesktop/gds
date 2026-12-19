//! Cached file clipboard contents for commands, the footer, cut appearance, and unfocused fallback.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::{Error, Mode, Payload, Snapshot, UriSnapshot};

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
        match &self.entry {
            CacheEntry::Platform(contents) => contents.snapshot.clone(),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(snapshot),
                ..
            } => Some(snapshot.clone()),
            CacheEntry::Empty
            | CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { .. },
                ..
            } => None,
        }
    }

    pub(super) fn current_uris(&self) -> Option<Arc<UriSnapshot>> {
        match &self.entry {
            CacheEntry::Platform(contents) => contents.uri_snapshot.clone(),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { snapshot, .. },
                ..
            } => Some(snapshot.clone()),
            CacheEntry::Empty
            | CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(_),
                ..
            } => None,
        }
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

    fn set_entry(&mut self, entry: CacheEntry) {
        self.generation = self.generation.wrapping_add(1);
        self.refreshing = false;
        self.cut_paths = match &entry {
            CacheEntry::Platform(OfferContents {
                snapshot: Some(snapshot),
                ..
            })
            | CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(snapshot),
                ..
            } if snapshot.mode == Mode::Cut => snapshot.paths.iter().cloned().collect(),
            _ => HashSet::new(),
        };
        self.cut_uris = match &entry {
            CacheEntry::Platform(OfferContents {
                uri_snapshot: Some(snapshot),
                ..
            })
            | CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { snapshot, .. },
                ..
            } if snapshot.mode == Mode::Cut => snapshot.uris.iter().cloned().collect(),
            _ => HashSet::new(),
        };
        self.entry = entry;
    }

    pub(super) fn note_pasted(&mut self, pasted: &Snapshot, succeeded: &[PathBuf]) {
        let (current, fallback_baseline) = match &self.entry {
            CacheEntry::Platform(OfferContents {
                snapshot: Some(current),
                ..
            }) => (current.clone(), None),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Local(current),
                baseline_revision,
            } => (current.clone(), Some(*baseline_revision)),
            _ => return,
        };
        if current.mode != Mode::Cut || current.identity != pasted.identity {
            return;
        }
        let completed: HashSet<_> = succeeded.iter().collect();
        let mut remaining = current.as_ref().clone();
        remaining.paths.retain(|path| !completed.contains(path));
        if remaining.paths.len() != current.paths.len() {
            if remaining.paths.is_empty() {
                self.clear();
            } else if let Some(baseline) = fallback_baseline {
                self.record_local_write(&remaining, baseline);
            } else {
                self.record_write(&remaining);
            }
        }
    }

    pub(super) fn note_uris_pasted(&mut self, pasted: &UriSnapshot, succeeded: &[String]) {
        let (current, copyable, fallback_baseline) = match &self.entry {
            CacheEntry::Platform(OfferContents {
                uri_snapshot: Some(current),
                remote_copy,
                ..
            }) => (current.clone(), *remote_copy, None),
            CacheEntry::LocalFallback {
                payload: FallbackPayload::Uris { snapshot, copyable },
                baseline_revision,
            } => (snapshot.clone(), *copyable, Some(*baseline_revision)),
            _ => return,
        };
        if current.mode != Mode::Cut || current.identity != pasted.identity {
            return;
        }
        let completed: HashSet<&str> = succeeded.iter().map(String::as_str).collect();
        let mut remaining = current.as_ref().clone();
        remaining
            .uris
            .retain(|uri| !completed.contains(uri.as_str()));
        if remaining.uris.len() != current.uris.len() {
            if remaining.uris.is_empty() {
                self.clear();
            } else if let Some(baseline) = fallback_baseline {
                self.record_local_uri_write(&remaining, copyable, baseline);
            } else {
                self.record_uri_write(&remaining, copyable);
            }
        }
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
