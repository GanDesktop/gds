//! Remote/mixed URI clipboard snapshots, cut tracking, and compare-and-swap (CAS) cleanup.

use std::{collections::HashSet, sync::Arc};

use zgui::platform::ClipboardError;
use zgui::prelude::{ClipboardKind, Get as _, try_use_clipboard};

use super::{
    Clipboard, Error, Identity, Mode, RemovalScope,
    native::{EncodedUris, NativeClipboard},
    should_use_local_fallback,
};

/// Validated remote/mixed URI clipboard snapshot carrying copy/cut intent and per-write CAS identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UriSnapshot {
    pub mode: Mode,
    pub uris: Vec<String>,
    pub identity: Identity,
}

impl UriSnapshot {
    pub fn can_cancel(&self) -> bool {
        self.mode == Mode::Cut && self.identity.is_owned()
    }

    pub(super) fn new(mode: Mode, uris: Vec<String>) -> Self {
        Self {
            mode,
            uris,
            identity: Identity::fresh(),
        }
    }

    pub(super) fn excluding(&self, current: &Self, removed: &[String]) -> Option<Vec<String>> {
        if self != current {
            return None;
        }
        let removed: HashSet<&str> = removed.iter().map(String::as_str).collect();
        let remaining: Vec<String> = self
            .uris
            .iter()
            .filter(|uri| !removed.contains(uri.as_str()))
            .cloned()
            .collect();
        (remaining.len() != self.uris.len()).then_some(remaining)
    }

    pub(super) fn remaining_after(
        &self,
        current: &Self,
        completed: &[String],
    ) -> Option<Vec<String>> {
        // Foreign offers have no per-copy identity. Never clear or overwrite a foreign owner.
        if self.mode != Mode::Cut || !self.identity.is_owned() || self != current {
            return None;
        }
        let completed: HashSet<&str> = completed.iter().map(String::as_str).collect();
        let remaining: Vec<String> = self
            .uris
            .iter()
            .filter(|uri| !completed.contains(uri.as_str()))
            .cloned()
            .collect();
        (remaining.len() != self.uris.len()).then_some(remaining)
    }
}

fn select_remaining_uris(
    expected: &UriSnapshot,
    current: &UriSnapshot,
    removed: &[String],
    scope: RemovalScope,
) -> Option<Vec<String>> {
    match scope {
        RemovalScope::ExplicitUserRemoval => expected.excluding(current, removed),
        RemovalScope::CompletedCut => expected.remaining_after(current, removed),
    }
}

impl Clipboard {
    pub fn uri_snapshot(&self) -> Option<Arc<UriSnapshot>> {
        self.0.revision.try_get()?;
        self.0.cache.borrow().current_uris()
    }

    pub fn uri_snapshot_untracked(&self) -> Option<Arc<UriSnapshot>> {
        self.0.cache.borrow().current_uris()
    }

    pub fn is_cut_uri(&self, uri: &str) -> bool {
        self.0.revision.try_get().is_some() && self.0.cache.borrow().is_cut_uri(uri)
    }

    /// Publish remote/mixed URIs with copy or cut intent and a fresh CAS identity.
    ///
    /// # Errors
    /// Reports invalid URI lists, size limits, or platform clipboard publication failures.
    pub async fn write_uris(&self, mode: Mode, uris: Vec<String>) -> Result<UriSnapshot, Error> {
        self.ensure_open()?;
        let pending = UriSnapshot::new(mode, uris);
        let EncodedUris {
            snapshot: written,
            copyable,
            entries,
        } = NativeClipboard::encode_uris(&pending)?;
        let seq = self.next_write_seq();
        if let Some(clip) = try_use_clipboard() {
            match clip
                .write_mime(ClipboardKind::Standard, entries, None)
                .await
            {
                Ok(()) => {
                    if self.0.write_seq.get() == seq {
                        self.0
                            .cache
                            .borrow_mut()
                            .record_uri_write(&written, copyable);
                        self.changed();
                    }
                    return Ok(written);
                }
                Err(error) if should_use_local_fallback(&error) => {
                    tracing::warn!(%error, "system clipboard write_mime fell back to in-process cache");
                    let baseline = NativeClipboard::probe_revision(&clip).await;
                    if self.0.write_seq.get() == seq {
                        self.0
                            .cache
                            .borrow_mut()
                            .record_local_uri_write(&written, copyable, baseline);
                        self.changed();
                    }
                    return Ok(written);
                }
                Err(error) => return Err(Error::Platform(error)),
            }
        }
        if self.0.write_seq.get() == seq {
            self.0
                .cache
                .borrow_mut()
                .record_local_uri_write(&written, copyable, None);
            self.changed();
        }
        Ok(written)
    }

    /// Remove specific URIs from an owned remote URI clipboard snapshot (e.g. `Esc` cancel cut or
    /// status popover removal).
    ///
    /// # Errors
    /// Reports invalid remaining URIs or platform clipboard write failures.
    pub async fn remove_uris(
        &self,
        expected: Arc<UriSnapshot>,
        uris: Vec<String>,
    ) -> Result<(), Error> {
        let result = self
            .remove_uri_entries(expected, uris, RemovalScope::ExplicitUserRemoval)
            .await;
        self.refresh();
        result
    }

    /// Compare-and-swap removal of completed remote cut URIs after a move finishes.
    ///
    /// Never overwrites newer or foreign clipboard contents, and keeps failed/skipped/cancelled
    /// items on the clipboard so the user can retry.
    ///
    /// # Errors
    /// Reports clipboard update failures while leaving completed remote moves intact.
    pub async fn finish_uri_cut(
        &self,
        expected: UriSnapshot,
        completed: Vec<String>,
    ) -> Result<(), Error> {
        let snapshot = expected.clone();
        let removed = completed.clone();
        let result = self
            .remove_uri_entries(Arc::new(expected), completed, RemovalScope::CompletedCut)
            .await;
        if result.is_ok() {
            self.0
                .cache
                .borrow_mut()
                .note_uris_pasted(&snapshot, &removed);
            self.changed();
            self.refresh();
        }
        result
    }

    async fn remove_uri_entries(
        &self,
        expected: Arc<UriSnapshot>,
        removed: Vec<String>,
        scope: RemovalScope,
    ) -> Result<(), Error> {
        self.ensure_open()?;
        if scope == RemovalScope::CompletedCut && (!expected.can_cancel() || removed.is_empty()) {
            return Ok(());
        }
        let Some(clip) = try_use_clipboard() else {
            self.remove_uris_from_local_cache(&expected, &removed, scope)?;
            return Ok(());
        };
        match NativeClipboard::read_offer(&clip).await {
            Ok(Some(offer)) => {
                self.ensure_open()?;
                if let Some(current) = NativeClipboard::decode_uris(&offer)? {
                    let Some(remaining) =
                        select_remaining_uris(&expected, &current, &removed, scope)
                    else {
                        return Ok(());
                    };
                    let (next_written, entries) = if remaining.is_empty() {
                        (None, Vec::new())
                    } else {
                        let next = UriSnapshot::new(expected.mode, remaining);
                        let EncodedUris {
                            snapshot: written,
                            copyable,
                            entries,
                        } = NativeClipboard::encode_uris(&next)?;
                        (Some((written, copyable)), entries)
                    };
                    let seq = self.next_write_seq();
                    match clip
                        .write_mime(ClipboardKind::Standard, entries, Some(offer.revision))
                        .await
                    {
                        Ok(()) => {
                            if self.0.write_seq.get() == seq {
                                let mut cache = self.0.cache.borrow_mut();
                                match next_written {
                                    Some((written, copyable)) => {
                                        cache.record_uri_write(&written, copyable);
                                    }
                                    None => cache.clear(),
                                }
                                drop(cache);
                                self.changed();
                            }
                            return Ok(());
                        }
                        Err(ClipboardError::Changed(_)) => return Ok(()),
                        Err(error) => return Err(Error::Platform(error)),
                    }
                }
                if self
                    .0
                    .cache
                    .borrow()
                    .fallback_matches_platform(Some(offer.revision))
                {
                    self.remove_uris_from_local_cache(&expected, &removed, scope)?;
                }
                Ok(())
            }
            Ok(None) => {
                if self.0.cache.borrow().fallback_matches_platform(None) {
                    self.remove_uris_from_local_cache(&expected, &removed, scope)?;
                }
                Ok(())
            }
            Err(error) if should_use_local_fallback(&error) => {
                if self.0.cache.borrow().is_local_fallback() {
                    self.remove_uris_from_local_cache(&expected, &removed, scope)?;
                }
                Ok(())
            }
            Err(error) => Err(Error::Platform(error)),
        }
    }

    fn remove_uris_from_local_cache(
        &self,
        expected: &UriSnapshot,
        removed: &[String],
        scope: RemovalScope,
    ) -> Result<(), Error> {
        let mut cache = self.0.cache.borrow_mut();
        let Some(current) = cache.current_uris() else {
            return Ok(());
        };
        let Some(remaining) = select_remaining_uris(expected, &current, removed, scope) else {
            return Ok(());
        };
        let baseline = cache.fallback_revision();
        if remaining.is_empty() {
            cache.clear();
        } else {
            let next = UriSnapshot::new(expected.mode, remaining);
            let EncodedUris {
                snapshot: written,
                copyable,
                ..
            } = NativeClipboard::encode_uris(&next)?;
            cache.record_local_uri_write(&written, copyable, baseline);
        }
        drop(cache);
        self.changed();
        Ok(())
    }
}
