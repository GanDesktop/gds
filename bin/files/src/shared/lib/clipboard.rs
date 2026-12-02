//! File clipboard interchange via `zgui`'s multi-MIME clipboard (`read_mime` / `write_mime`),
//! backed by an in-process `Snapshot` cache and unfocused fallback for headless/Weston runs.

mod native;
mod protocol;
mod state;

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use super::ApplicationService;
use gds::{
    app::Gds,
    service::{desktop::file_transfer, task_manager::Scope},
};
use native::{DecodedUris, EncodedSnapshot, EncodedUris, NativeClipboard};
use protocol::Formats;
use serde::{Deserialize, Serialize};
use state::{Cache, OfferProbe, ProbedOffer};
use zgui::platform::{ClipboardError, ClipboardMimeOffer};
use zgui::prelude::{ClipboardKind, LocalStorage, RwSignal, try_use_clipboard};
use zgui::reactive::{on_cleanup_local, prelude::*, spawn_local};

/// Encodes local filesystem `paths` as `(text/uri-list, text/plain;charset=utf-8)` payloads for
/// native cross-window drag offers.
///
/// # Errors
/// Reports unrepresentable paths or payloads exceeding the transfer size limit.
pub fn encode_drag_payloads(paths: &[PathBuf]) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let uri_list = Formats::encode_uris(paths)?;
    let plain_text = Formats::encode_plain_paths(paths, &uri_list);
    Ok((uri_list, plain_text))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Copy,
    Cut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity(pub(super) Option<String>);

impl Identity {
    fn fresh() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(1);
        Self(Some(format!(
            "gds:{}:{:?}:{}",
            std::process::id(),
            SystemTime::now(),
            SERIAL.fetch_add(1, Ordering::Relaxed),
        )))
    }

    fn is_owned(&self) -> bool {
        self.0.is_some()
    }

    /// # Errors
    /// Rejects an empty or non-text clipboard identity.
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let value = std::str::from_utf8(bytes)
            .map_err(|_| Error::InvalidPayload("clipboard identity must be UTF-8".into()))?;
        if value.is_empty() {
            return Err(Error::InvalidPayload("clipboard identity is empty".into()));
        }
        Ok(Self(Some(value.to_owned())))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub mode: Mode,
    pub paths: Vec<PathBuf>,
    pub identity: Identity,
}

impl Snapshot {
    pub fn can_cancel(&self) -> bool {
        self.mode == Mode::Cut && self.identity.is_owned()
    }

    /// # Errors
    /// Rejects empty selections and paths that are not absolute named filesystem entries.
    fn new(mode: Mode, paths: Vec<PathBuf>) -> Result<Self, Error> {
        let paths = Self::validate_paths(paths)?;
        Ok(Self {
            mode,
            paths,
            identity: Identity::fresh(),
        })
    }

    /// # Errors
    /// Rejects empty or non-local filesystem entry paths.
    fn validate_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, Error> {
        let mut seen = HashSet::new();
        let mut unique = Vec::with_capacity(paths.len());
        for path in paths {
            if !path.is_absolute()
                || !matches!(path.components().next_back(), Some(Component::Normal(_)))
                || path.as_os_str().as_encoded_bytes().contains(&0)
            {
                return Err(Error::InvalidPath(path));
            }
            if seen.insert(path.clone()) {
                unique.push(path);
            }
        }
        if unique.is_empty() {
            return Err(Error::EmptySelection);
        }
        Ok(unique)
    }

    fn excluding(&self, current: &Self, removed: &[PathBuf]) -> Option<Vec<PathBuf>> {
        if self != current {
            return None;
        }
        let removed: HashSet<&Path> = removed.iter().map(PathBuf::as_path).collect();
        let remaining: Vec<_> = self
            .paths
            .iter()
            .filter(|path| !removed.contains(path.as_path()))
            .cloned()
            .collect();
        (remaining.len() != self.paths.len()).then_some(remaining)
    }

    fn remaining_after(&self, current: &Self, succeeded: &[PathBuf]) -> Option<Vec<PathBuf>> {
        // Foreign offers have no per-copy identity. Do not overwrite their owner,
        // even if another copy happens to contain exactly the same path list.
        if self.mode != Mode::Cut || !self.identity.is_owned() || self != current {
            return None;
        }
        let completed: HashSet<&Path> = succeeded.iter().map(PathBuf::as_path).collect();
        let remaining: Vec<_> = self
            .paths
            .iter()
            .filter(|path| !completed.contains(path.as_path()))
            .cloned()
            .collect();
        (remaining.len() != self.paths.len()).then_some(remaining)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the Files clipboard is closed")]
    Closed,
    #[error("no files are selected")]
    EmptySelection,
    #[error("clipboard path is not an absolute named filesystem entry: {0}")]
    InvalidPath(PathBuf),
    #[error("clipboard contains an unsupported or non-local file URI: {0}")]
    InvalidUri(String),
    #[error("invalid file clipboard data: {0}")]
    InvalidPayload(String),
    #[error("file clipboard payload exceeds the supported size")]
    TooLarge,
    #[error("file clipboard I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("file clipboard data could not be encoded or decoded: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    PortalTransfer(#[from] file_transfer::Error),
    #[error(transparent)]
    Platform(#[from] ClipboardError),
}

pub(crate) enum Payload {
    Empty,
    Local(Snapshot),
    Uris { mode: Mode, uris: Vec<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemovalScope {
    ExplicitUserRemoval,
    CompletedCut,
}

#[derive(Clone)]
pub(crate) struct Clipboard(Rc<ClipboardState>);

struct ClipboardState {
    app: Gds,
    cache: RefCell<Cache>,
    write_seq: Cell<u64>,
    revision: RwSignal<u64, LocalStorage>,
}

struct RefreshGuard {
    weak: std::rc::Weak<ClipboardState>,
    generation: u64,
    completed: bool,
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        if !self.completed
            && let Some(state) = self.weak.upgrade()
        {
            state
                .cache
                .borrow_mut()
                .finish_refresh_unchanged(self.generation);
        }
    }
}

fn should_use_local_fallback(error: &ClipboardError) -> bool {
    matches!(
        error,
        ClipboardError::NotFocused(_)
            | ClipboardError::UnsupportedFormat(_)
            | ClipboardError::UnsupportedKind(_)
    )
}

fn select_remaining(
    expected: &Snapshot,
    current: &Snapshot,
    removed: &[PathBuf],
    scope: RemovalScope,
) -> Option<Vec<PathBuf>> {
    match scope {
        RemovalScope::ExplicitUserRemoval => expected.excluding(current, removed),
        RemovalScope::CompletedCut => expected.remaining_after(current, removed),
    }
}

async fn check_paths_accessible(scope: Scope, paths: Vec<PathBuf>) -> bool {
    if scope.has_runtime() {
        scope
            .spawn_blocking_named("Check clipboard path accessibility", move || {
                file_transfer::all_paths_accessible(&paths)
            })
            .await
            .unwrap_or(false)
    } else {
        file_transfer::all_paths_accessible(&paths)
    }
}

impl Clipboard {
    pub fn for_application(app: &Gds) -> Self {
        app.with(|| {
            if let Some(clipboard) = ApplicationService::get() {
                return clipboard;
            }
            let clipboard = Self(Rc::new(ClipboardState {
                app: app.clone(),
                cache: RefCell::new(Cache::default()),
                write_seq: Cell::new(0),
                revision: RwSignal::new_local(0),
            }));
            ApplicationService::install(clipboard.clone());
            let closing = clipboard.clone();
            on_cleanup_local(move || {
                closing.next_write_seq();
                closing.0.cache.borrow_mut().clear();
            });
            clipboard
        })
    }

    fn changed(&self) {
        self.0
            .revision
            .try_update(|revision| *revision = revision.wrapping_add(1));
    }

    fn ensure_open(&self) -> Result<(), Error> {
        if self.0.app.tasks().is_shutting_down() {
            return Err(Error::Closed);
        }
        Ok(())
    }

    fn next_write_seq(&self) -> u64 {
        let next = self.0.write_seq.get().wrapping_add(1);
        self.0.write_seq.set(next);
        next
    }

    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.0.revision.try_get()?;
        self.0.cache.borrow().current()
    }

    pub fn snapshot_untracked(&self) -> Option<Arc<Snapshot>> {
        self.0.cache.borrow().current()
    }

    pub fn is_cut(&self, path: &Path) -> bool {
        self.0.revision.try_get().is_some() && self.0.cache.borrow().is_cut(path)
    }

    pub fn can_paste_untracked(&self) -> bool {
        self.0.cache.borrow().can_paste()
    }

    pub fn refresh(&self) {
        if self.ensure_open().is_err() {
            return;
        }
        let Some(clip) = try_use_clipboard() else {
            return;
        };
        let Some(generation) = self.0.cache.borrow_mut().begin_refresh() else {
            return;
        };
        let weak = Rc::downgrade(&self.0);
        let cancel = self.0.app.tasks().scope().token();
        let task_body = async move {
            let mut guard = RefreshGuard {
                weak: weak.clone(),
                generation,
                completed: false,
            };
            let offer_result = NativeClipboard::read_offer(&clip).await;
            let Some(state) = weak.upgrade() else {
                guard.completed = true;
                return;
            };
            if cancel.is_cancelled() {
                return;
            }
            let clipboard = Clipboard(state);
            let changed = match offer_result {
                Ok(opt_offer) => {
                    let observed_rev = opt_offer.as_ref().map(|offer| offer.revision);
                    match opt_offer.as_ref().map(Self::interpret_offer) {
                        Some(Ok(probed @ ProbedOffer::Available(_))) => clipboard
                            .0
                            .cache
                            .borrow_mut()
                            .reconcile(generation, Ok(probed)),
                        Some(Err(error)) => clipboard
                            .0
                            .cache
                            .borrow_mut()
                            .reconcile(generation, Err(error)),
                        None | Some(Ok(ProbedOffer::Empty)) => {
                            let preserve = clipboard
                                .0
                                .cache
                                .borrow()
                                .fallback_matches_platform(observed_rev);
                            if preserve {
                                clipboard
                                    .0
                                    .cache
                                    .borrow_mut()
                                    .finish_refresh_unchanged(generation);
                                false
                            } else {
                                clipboard
                                    .0
                                    .cache
                                    .borrow_mut()
                                    .reconcile(generation, Ok(ProbedOffer::Empty))
                            }
                        }
                    }
                }
                Err(error) => clipboard
                    .0
                    .cache
                    .borrow_mut()
                    .reconcile(generation, Err(Error::Platform(error))),
            };
            guard.completed = true;
            if changed {
                clipboard.changed();
            }
        };
        self.0.app.with(|| drop(spawn_local(task_body)));
    }

    fn interpret_offer(offer: &ClipboardMimeOffer) -> Result<ProbedOffer, Error> {
        let portal_transfer = NativeClipboard::offers_portal_transfer(offer);
        let remote_copy = match NativeClipboard::decode_uris(offer) {
            Ok(Some(DecodedUris { mode, uris })) => {
                mode == Mode::Copy && Formats::copyable_uris(&uris)
            }
            Ok(None) => false,
            Err(error) if portal_transfer => {
                tracing::debug!(
                    %error,
                    "ignoring unreadable URI offer while portal file transfer is available"
                );
                false
            }
            Err(error) => return Err(error),
        };
        match NativeClipboard::decode_snapshot(offer) {
            Ok(snapshot) => Ok(OfferProbe {
                snapshot,
                remote_copy,
                portal_transfer,
            }
            .into()),
            Err(Error::InvalidUri(_)) => Ok(OfferProbe {
                snapshot: None,
                remote_copy,
                portal_transfer,
            }
            .into()),
            Err(error) if portal_transfer => {
                tracing::debug!(%error, "ignoring non-local file offer while portal file transfer is available");
                Ok(OfferProbe {
                    snapshot: None,
                    remote_copy,
                    portal_transfer: true,
                }
                .into())
            }
            Err(error) => Err(error),
        }
    }

    /// # Errors
    /// Reports invalid selections, encoding limits, or platform clipboard errors.
    pub async fn write(&self, mode: Mode, paths: Vec<PathBuf>) -> Result<Snapshot, Error> {
        self.ensure_open()?;
        let snapshot = Snapshot::new(mode, paths)?;
        let EncodedSnapshot {
            snapshot: written,
            entries,
        } = NativeClipboard::encode_snapshot(&snapshot)?;
        let lazy = NativeClipboard::portal_lazy_providers(
            self.0.app.tasks().scope(),
            written.paths.clone(),
        );
        let seq = self.next_write_seq();
        if let Some(clip) = try_use_clipboard() {
            match clip
                .write_mime_with_providers(ClipboardKind::Standard, entries, lazy, None)
                .await
            {
                Ok(()) => {
                    if self.0.write_seq.get() == seq {
                        self.0.cache.borrow_mut().record_write(&written);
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
                            .record_local_write(&written, baseline);
                        self.changed();
                    }
                    return Ok(written);
                }
                Err(error) => return Err(Error::Platform(error)),
            }
        }
        if self.0.write_seq.get() == seq {
            self.0.cache.borrow_mut().record_local_write(&written, None);
            self.changed();
        }
        Ok(written)
    }

    async fn retrieve_portal_snapshot(&self, key: String) -> Result<Snapshot, Error> {
        let task = self
            .0
            .app
            .tasks()
            .scope()
            .spawn_named("Retrieve portal clipboard files", async move {
                file_transfer::retrieve_files(&key).await
            });
        let retrieved = task.await.map_err(|error| {
            Error::InvalidPayload(format!("portal file transfer task failed: {error}"))
        })??;
        Ok(Snapshot {
            mode: Mode::Copy,
            paths: Snapshot::validate_paths(retrieved)?,
            identity: Identity(None),
        })
    }

    /// # Errors
    /// Reports invalid file or remote URI payloads.
    pub async fn read_payload(&self) -> Result<Payload, Error> {
        self.ensure_open()?;
        if let Some(clip) = try_use_clipboard() {
            let offer = NativeClipboard::read_offer(&clip).await;
            self.ensure_open()?;
            match offer {
                Ok(Some(offer)) => {
                    let offers_portal = NativeClipboard::offers_portal_transfer(&offer);
                    let mut deferred_error: Option<Error> = None;
                    match NativeClipboard::decode_snapshot(&offer) {
                        Ok(Some(snapshot)) => {
                            let directly_usable = if snapshot.identity.is_owned() || !offers_portal
                            {
                                true
                            } else if file_transfer::is_sandboxed() {
                                false
                            } else {
                                check_paths_accessible(
                                    self.0.app.tasks().scope(),
                                    snapshot.paths.clone(),
                                )
                                .await
                            };
                            if directly_usable {
                                return Ok(Payload::Local(snapshot));
                            }
                        }
                        Ok(None) => {}
                        Err(Error::InvalidUri(_)) => match NativeClipboard::decode_uris(&offer) {
                            Ok(Some(DecodedUris { mode, uris }))
                                if !offers_portal || Formats::copyable_uris(&uris) =>
                            {
                                return Ok(Payload::Uris { mode, uris });
                            }
                            Ok(_) => {}
                            Err(error) if offers_portal => {
                                deferred_error = Some(error);
                            }
                            Err(error) => return Err(error),
                        },
                        Err(error) if offers_portal => {
                            deferred_error = Some(error);
                        }
                        Err(error) => return Err(error),
                    }
                    if offers_portal {
                        if let Some(key) = NativeClipboard::read_portal_transfer_key(&clip).await? {
                            let snapshot = self.retrieve_portal_snapshot(key).await?;
                            return Ok(Payload::Local(snapshot));
                        }
                        if let Some(error) = deferred_error {
                            return Err(error);
                        }
                    }
                    let cache = self.0.cache.borrow();
                    if cache.fallback_matches_platform(Some(offer.revision)) {
                        return Ok(cache.fallback_payload());
                    }
                    return Ok(Payload::Empty);
                }
                Ok(None) => {
                    let cache = self.0.cache.borrow();
                    if cache.fallback_matches_platform(None) {
                        return Ok(cache.fallback_payload());
                    }
                    return Ok(Payload::Empty);
                }
                Err(error) if should_use_local_fallback(&error) => {
                    let cache = self.0.cache.borrow();
                    if cache.is_local_fallback() {
                        return Ok(cache.fallback_payload());
                    }
                    return Ok(Payload::Empty);
                }
                Err(error) => return Err(Error::Platform(error)),
            }
        }
        let cache = self.0.cache.borrow();
        Ok(cache.fallback_payload())
    }

    /// # Errors
    /// Reports invalid remaining paths, encoding failures, or clipboard write errors.
    pub async fn remove(&self, expected: Arc<Snapshot>, paths: Vec<PathBuf>) -> Result<(), Error> {
        let result = self
            .remove_paths(expected, paths, RemovalScope::ExplicitUserRemoval)
            .await;
        self.refresh();
        result
    }

    /// # Errors
    /// Reports invalid URI lists or clipboard publication failures.
    pub async fn write_uris(&self, uris: Vec<String>) -> Result<(), Error> {
        self.ensure_open()?;
        let EncodedUris {
            uris: checked,
            copyable,
            entries,
        } = NativeClipboard::encode_uris(&uris)?;
        let seq = self.next_write_seq();
        if let Some(clip) = try_use_clipboard() {
            match clip
                .write_mime(ClipboardKind::Standard, entries, None)
                .await
            {
                Ok(()) => {
                    if self.0.write_seq.get() == seq {
                        self.0.cache.borrow_mut().record_uri_copy(copyable);
                        self.changed();
                    }
                    return Ok(());
                }
                Err(error) if should_use_local_fallback(&error) => {
                    tracing::warn!(%error, "system clipboard write_mime fell back to in-process cache");
                    let baseline = NativeClipboard::probe_revision(&clip).await;
                    if self.0.write_seq.get() == seq {
                        self.0
                            .cache
                            .borrow_mut()
                            .record_local_uri_copy(copyable, checked, baseline);
                        self.changed();
                    }
                    return Ok(());
                }
                Err(error) => return Err(Error::Platform(error)),
            }
        }
        if self.0.write_seq.get() == seq {
            self.0
                .cache
                .borrow_mut()
                .record_local_uri_copy(copyable, checked, None);
            self.changed();
        }
        Ok(())
    }

    /// # Errors
    /// Reports clipboard update failures while leaving completed filesystem moves intact.
    pub async fn finish_cut(
        &self,
        expected: Snapshot,
        succeeded: Vec<PathBuf>,
    ) -> Result<(), Error> {
        let snapshot = expected.clone();
        let removed = succeeded.clone();
        let result = self
            .remove_paths(Arc::new(expected), succeeded, RemovalScope::CompletedCut)
            .await;
        if result.is_ok() {
            self.0.cache.borrow_mut().note_pasted(&snapshot, &removed);
            self.changed();
            self.refresh();
        }
        result
    }

    async fn remove_paths(
        &self,
        expected: Arc<Snapshot>,
        removed: Vec<PathBuf>,
        scope: RemovalScope,
    ) -> Result<(), Error> {
        self.ensure_open()?;
        if scope == RemovalScope::CompletedCut && (!expected.can_cancel() || removed.is_empty()) {
            return Ok(());
        }
        let Some(clip) = try_use_clipboard() else {
            self.remove_from_local_cache(&expected, &removed, scope)?;
            return Ok(());
        };
        match NativeClipboard::read_offer(&clip).await {
            Ok(Some(offer)) => {
                self.ensure_open()?;
                if let Some(current) = NativeClipboard::decode_snapshot(&offer)? {
                    let Some(remaining) = select_remaining(&expected, &current, &removed, scope)
                    else {
                        return Ok(());
                    };
                    let (next_snapshot, entries, lazy) = if remaining.is_empty() {
                        (None, Vec::new(), Vec::new())
                    } else {
                        let next = Snapshot::new(expected.mode, remaining)?;
                        let EncodedSnapshot {
                            snapshot: written,
                            entries,
                        } = NativeClipboard::encode_snapshot(&next)?;
                        let lazy = NativeClipboard::portal_lazy_providers(
                            self.0.app.tasks().scope(),
                            written.paths.clone(),
                        );
                        (Some(written), entries, lazy)
                    };
                    let seq = self.next_write_seq();
                    match clip
                        .write_mime_with_providers(
                            ClipboardKind::Standard,
                            entries,
                            lazy,
                            Some(offer.revision),
                        )
                        .await
                    {
                        Ok(()) => {
                            if self.0.write_seq.get() == seq {
                                let mut cache = self.0.cache.borrow_mut();
                                match next_snapshot {
                                    Some(written) => cache.record_write(&written),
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
                    self.remove_from_local_cache(&expected, &removed, scope)?;
                }
                Ok(())
            }
            Ok(None) => {
                if self.0.cache.borrow().fallback_matches_platform(None) {
                    self.remove_from_local_cache(&expected, &removed, scope)?;
                }
                Ok(())
            }
            Err(error) if should_use_local_fallback(&error) => {
                if self.0.cache.borrow().is_local_fallback() {
                    self.remove_from_local_cache(&expected, &removed, scope)?;
                }
                Ok(())
            }
            Err(error) => Err(Error::Platform(error)),
        }
    }

    fn remove_from_local_cache(
        &self,
        expected: &Snapshot,
        removed: &[PathBuf],
        scope: RemovalScope,
    ) -> Result<(), Error> {
        let mut cache = self.0.cache.borrow_mut();
        let Some(current) = cache.current() else {
            return Ok(());
        };
        let Some(remaining) = select_remaining(expected, &current, removed, scope) else {
            return Ok(());
        };
        let baseline = cache.fallback_revision();
        if remaining.is_empty() {
            cache.clear();
        } else {
            let next = Snapshot::new(expected.mode, remaining)?;
            let EncodedSnapshot {
                snapshot: written, ..
            } = NativeClipboard::encode_snapshot(&next)?;
            cache.record_local_write(&written, baseline);
        }
        drop(cache);
        self.changed();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
