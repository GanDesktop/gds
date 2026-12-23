//! Generic clipboard snapshot write, compare-and-swap (CAS) removal, and cache-update helpers
//! shared by local filesystem [`Snapshot`] and remote/mixed [`UriSnapshot`] payloads.

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use gds::service::task_manager::Scope;
use zgui::platform::{ClipboardError, ClipboardMime, ClipboardMimeOffer, LazyMimeProvider};
use zgui::prelude::{ClipboardKind, Clipboards, try_use_clipboard};

use super::{
    Clipboard, Error, Identity, Mode, Snapshot, UriSnapshot,
    native::{EncodedSnapshot, EncodedUris, NativeClipboard},
    should_use_local_fallback,
    state::{Cache, CacheOrigin, CachedEntry},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemovalScope {
    ExplicitUserRemoval,
    CompletedCut,
}

/// Internal abstraction unifying local-path ([`Snapshot`]) and remote/mixed-URI
/// ([`UriSnapshot`]) snapshots across shared write, CAS removal, and cache paths.
pub(super) trait ClipboardSnapshot: Sized + Clone + PartialEq {
    type Item: Clone + Eq + std::hash::Hash;
    type Meta: Copy;

    fn mode(&self) -> Mode;
    fn identity(&self) -> &Identity;
    fn items(&self) -> &[Self::Item];
    fn items_mut(&mut self) -> &mut Vec<Self::Item>;

    fn build(mode: Mode, items: Vec<Self::Item>) -> Result<Self, Error>;

    fn encode(&self) -> Result<(Self, Self::Meta, Vec<ClipboardMime>), Error>;

    fn lazy_providers(&self, _scope: &Scope) -> Vec<(String, LazyMimeProvider)> {
        Vec::new()
    }

    fn decode(offer: &ClipboardMimeOffer) -> Result<Option<Self>, Error>;

    fn cached_entry(cache: &Cache) -> Option<CachedEntry<Self>>;

    fn store(cache: &mut Cache, written: &Self, meta: Self::Meta, origin: CacheOrigin);

    fn can_cancel_owned(&self) -> bool {
        self.mode() == Mode::Cut && self.identity().is_owned()
    }

    fn excluding_items(&self, current: &Self, removed: &[Self::Item]) -> Option<Vec<Self::Item>> {
        if self != current {
            return None;
        }
        let removed: HashSet<&Self::Item> = removed.iter().collect();
        let items = self.items();
        let remaining: Vec<Self::Item> = items
            .iter()
            .filter(|item| !removed.contains(item))
            .cloned()
            .collect();
        (remaining.len() != items.len()).then_some(remaining)
    }

    fn remaining_after_cut(
        &self,
        current: &Self,
        completed: &[Self::Item],
    ) -> Option<Vec<Self::Item>> {
        // Foreign offers have no per-copy identity. Do not overwrite their owner,
        // even if another copy happens to contain exactly the same item list.
        if !self.can_cancel_owned() {
            return None;
        }
        self.excluding_items(current, completed)
    }
}

impl ClipboardSnapshot for Snapshot {
    type Item = PathBuf;
    type Meta = ();

    fn mode(&self) -> Mode {
        self.mode
    }

    fn identity(&self) -> &Identity {
        &self.identity
    }

    fn items(&self) -> &[PathBuf] {
        &self.paths
    }

    fn items_mut(&mut self) -> &mut Vec<PathBuf> {
        &mut self.paths
    }

    fn build(mode: Mode, items: Vec<PathBuf>) -> Result<Self, Error> {
        Self::new(mode, items)
    }

    fn encode(&self) -> Result<(Self, (), Vec<ClipboardMime>), Error> {
        let EncodedSnapshot { snapshot, entries } = NativeClipboard::encode_snapshot(self)?;
        Ok((snapshot, (), entries))
    }

    fn lazy_providers(&self, scope: &Scope) -> Vec<(String, LazyMimeProvider)> {
        NativeClipboard::portal_lazy_providers(scope.clone(), self.paths.clone())
    }

    fn decode(offer: &ClipboardMimeOffer) -> Result<Option<Self>, Error> {
        NativeClipboard::decode_snapshot(offer)
    }

    fn cached_entry(cache: &Cache) -> Option<CachedEntry<Self>> {
        cache.local_entry()
    }

    fn store(cache: &mut Cache, written: &Self, (): (), origin: CacheOrigin) {
        match origin {
            CacheOrigin::Platform => cache.record_write(written),
            CacheOrigin::LocalFallback(baseline) => cache.record_local_write(written, baseline),
        }
    }
}

impl ClipboardSnapshot for UriSnapshot {
    type Item = String;
    type Meta = bool;

    fn mode(&self) -> Mode {
        self.mode
    }

    fn identity(&self) -> &Identity {
        &self.identity
    }

    fn items(&self) -> &[String] {
        &self.uris
    }

    fn items_mut(&mut self) -> &mut Vec<String> {
        &mut self.uris
    }

    fn build(mode: Mode, items: Vec<String>) -> Result<Self, Error> {
        Ok(Self::new(mode, items))
    }

    fn encode(&self) -> Result<(Self, bool, Vec<ClipboardMime>), Error> {
        let EncodedUris {
            snapshot,
            copyable,
            entries,
        } = NativeClipboard::encode_uris(self)?;
        Ok((snapshot, copyable, entries))
    }

    fn decode(offer: &ClipboardMimeOffer) -> Result<Option<Self>, Error> {
        NativeClipboard::decode_uris(offer)
    }

    fn cached_entry(cache: &Cache) -> Option<CachedEntry<Self>> {
        cache.uri_entry()
    }

    fn store(cache: &mut Cache, written: &Self, copyable: bool, origin: CacheOrigin) {
        match origin {
            CacheOrigin::Platform => cache.record_uri_write(written, copyable),
            CacheOrigin::LocalFallback(baseline) => {
                cache.record_local_uri_write(written, copyable, baseline);
            }
        }
    }
}

fn select_remaining<S: ClipboardSnapshot>(
    expected: &S,
    current: &S,
    removed: &[S::Item],
    scope: RemovalScope,
) -> Option<Vec<S::Item>> {
    match scope {
        RemovalScope::ExplicitUserRemoval => expected.excluding_items(current, removed),
        RemovalScope::CompletedCut => expected.remaining_after_cut(current, removed),
    }
}

async fn write_to_platform(
    clip: &Clipboards,
    entries: Vec<ClipboardMime>,
    lazy: Vec<(String, LazyMimeProvider)>,
    expected_revision: Option<u64>,
) -> Result<(), ClipboardError> {
    if lazy.is_empty() {
        clip.write_mime(ClipboardKind::Standard, entries, expected_revision)
            .await
    } else {
        clip.write_mime_with_providers(ClipboardKind::Standard, entries, lazy, expected_revision)
            .await
    }
}

impl Clipboard {
    pub(super) async fn write_snapshot<S: ClipboardSnapshot>(
        &self,
        mode: Mode,
        items: Vec<S::Item>,
    ) -> Result<S, Error> {
        self.ensure_open()?;
        let pending = S::build(mode, items)?;
        let (written, meta, entries) = pending.encode()?;
        let lazy = written.lazy_providers(&self.0.app.tasks().scope());
        let seq = self.next_write_seq();
        if let Some(clip) = try_use_clipboard() {
            match write_to_platform(&clip, entries, lazy, None).await {
                Ok(()) => {
                    if self.0.write_seq.get() == seq {
                        S::store(
                            &mut self.0.cache.borrow_mut(),
                            &written,
                            meta,
                            CacheOrigin::Platform,
                        );
                        self.changed();
                    }
                    return Ok(written);
                }
                Err(error) if should_use_local_fallback(&error) => {
                    tracing::warn!(%error, "system clipboard write_mime fell back to in-process cache");
                    let baseline = NativeClipboard::probe_revision(&clip).await;
                    if self.0.write_seq.get() == seq {
                        S::store(
                            &mut self.0.cache.borrow_mut(),
                            &written,
                            meta,
                            CacheOrigin::LocalFallback(baseline),
                        );
                        self.changed();
                    }
                    return Ok(written);
                }
                Err(error) => return Err(Error::Platform(error)),
            }
        }
        if self.0.write_seq.get() == seq {
            S::store(
                &mut self.0.cache.borrow_mut(),
                &written,
                meta,
                CacheOrigin::LocalFallback(None),
            );
            self.changed();
        }
        Ok(written)
    }

    pub(super) async fn remove_snapshot<S: ClipboardSnapshot>(
        &self,
        expected: Arc<S>,
        items: Vec<S::Item>,
    ) -> Result<(), Error> {
        let result = self
            .remove_entries(expected, items, RemovalScope::ExplicitUserRemoval)
            .await;
        self.refresh();
        result
    }

    pub(super) async fn finish_cut_snapshot<S: ClipboardSnapshot>(
        &self,
        expected: S,
        completed: Vec<S::Item>,
    ) -> Result<(), Error> {
        let snapshot = expected.clone();
        let removed = completed.clone();
        let result = self
            .remove_entries(Arc::new(expected), completed, RemovalScope::CompletedCut)
            .await;
        if result.is_ok() {
            self.0
                .cache
                .borrow_mut()
                .note_pasted_snapshot(&snapshot, &removed);
            self.changed();
            self.refresh();
        }
        result
    }

    async fn remove_entries<S: ClipboardSnapshot>(
        &self,
        expected: Arc<S>,
        removed: Vec<S::Item>,
        scope: RemovalScope,
    ) -> Result<(), Error> {
        self.ensure_open()?;
        if scope == RemovalScope::CompletedCut
            && (!expected.can_cancel_owned() || removed.is_empty())
        {
            return Ok(());
        }
        let Some(clip) = try_use_clipboard() else {
            self.remove_from_local_cache(expected.as_ref(), &removed, scope)?;
            return Ok(());
        };
        match NativeClipboard::read_offer(&clip).await {
            Ok(Some(offer)) => {
                self.ensure_open()?;
                if let Some(current) = S::decode(&offer)? {
                    let Some(remaining) =
                        select_remaining(expected.as_ref(), &current, &removed, scope)
                    else {
                        return Ok(());
                    };
                    let (next_written, entries, lazy) = if remaining.is_empty() {
                        (None, Vec::new(), Vec::new())
                    } else {
                        let next = S::build(expected.mode(), remaining)?;
                        let (written, meta, entries) = next.encode()?;
                        let lazy = written.lazy_providers(&self.0.app.tasks().scope());
                        (Some((written, meta)), entries, lazy)
                    };
                    let seq = self.next_write_seq();
                    match write_to_platform(&clip, entries, lazy, Some(offer.revision)).await {
                        Ok(()) => {
                            if self.0.write_seq.get() == seq {
                                let mut cache = self.0.cache.borrow_mut();
                                match next_written {
                                    Some((written, meta)) => {
                                        S::store(&mut cache, &written, meta, CacheOrigin::Platform);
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
                    self.remove_from_local_cache(expected.as_ref(), &removed, scope)?;
                }
                Ok(())
            }
            Ok(None) => {
                if self.0.cache.borrow().fallback_matches_platform(None) {
                    self.remove_from_local_cache(expected.as_ref(), &removed, scope)?;
                }
                Ok(())
            }
            Err(error) if should_use_local_fallback(&error) => {
                if self.0.cache.borrow().is_local_fallback() {
                    self.remove_from_local_cache(expected.as_ref(), &removed, scope)?;
                }
                Ok(())
            }
            Err(error) => Err(Error::Platform(error)),
        }
    }

    fn remove_from_local_cache<S: ClipboardSnapshot>(
        &self,
        expected: &S,
        removed: &[S::Item],
        scope: RemovalScope,
    ) -> Result<(), Error> {
        let mut cache = self.0.cache.borrow_mut();
        let Some(entry) = S::cached_entry(&cache) else {
            return Ok(());
        };
        let Some(remaining) = select_remaining(expected, &entry.snapshot, removed, scope) else {
            return Ok(());
        };
        let baseline = cache.fallback_revision();
        if remaining.is_empty() {
            cache.clear();
        } else {
            let next = S::build(expected.mode(), remaining)?;
            let (written, meta, _) = next.encode()?;
            S::store(
                &mut cache,
                &written,
                meta,
                CacheOrigin::LocalFallback(baseline),
            );
        }
        drop(cache);
        self.changed();
        Ok(())
    }
}
