//! Remote/mixed URI clipboard snapshots, cut tracking, and compare-and-swap (CAS) cleanup.

use std::sync::Arc;

use zgui::prelude::Get as _;

use super::{Clipboard, Error, Identity, Mode, ops::ClipboardSnapshot};

/// Validated remote/mixed URI clipboard snapshot carrying copy/cut intent and per-write CAS identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UriSnapshot {
    pub mode: Mode,
    pub uris: Vec<String>,
    pub identity: Identity,
}

impl UriSnapshot {
    pub fn can_cancel(&self) -> bool {
        ClipboardSnapshot::can_cancel_owned(self)
    }

    pub(super) fn new(mode: Mode, uris: Vec<String>) -> Self {
        Self {
            mode,
            uris,
            identity: Identity::fresh(),
        }
    }

    #[cfg(test)]
    pub(super) fn remaining_after(
        &self,
        current: &Self,
        completed: &[String],
    ) -> Option<Vec<String>> {
        ClipboardSnapshot::remaining_after_cut(self, current, completed)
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
        self.write_snapshot(mode, uris).await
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
        self.remove_snapshot(expected, uris).await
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
        self.finish_cut_snapshot(expected, completed).await
    }
}
