//! Decode, clipboard, portal and disk workflows.
use std::path::Path;

use gds::{
    service::{
        file_inspection::{Kind as InspectionKind, Request as InspectionRequest, Source},
        image::{
            self as engine,
            decode::{DecodeLimits, decode_origin, decode_preview},
            io::SaveMode,
            metadata::inspect_bytes,
        },
    },
    t_untracked,
    ui::file_inspection::State as InspectionState,
};

use super::{commands::Command, *};
use crate::{
    entities::{catalog, metadata},
    features::{
        desktop_actions::{self, PickMode, RenameError},
        edit_canvas::ToolMode,
        export, metadata_edit,
    },
    shared::clipboard,
};

const PREFETCH_RADIUS: usize = 6;

pub(super) fn inspection_source(path: &Path, meta: &catalog::CatalogEntryMeta) -> Source {
    Source {
        path: path.to_path_buf(),
        kind: InspectionKind::Image,
        mime: None,
        mime_ancestors: Vec::new(),
        size: meta.bytes,
        modified: meta.modified,
    }
}

impl Page {
    pub(super) fn path(self) -> Option<PathBuf> {
        self.read(|s| s.doc.as_ref()?.decoded.origin.path().map(ToOwned::to_owned))
    }

    pub(super) fn open_path(self, path: PathBuf) {
        self.request(Pending::Open {
            origin: Origin::LocalFile { path, stamp: None },
            catalog: None,
        });
    }

    pub(super) fn open_directory(self, dir: PathBuf) {
        let w = self.window();
        if w.busy.get_untracked() {
            return;
        }
        self.flush_text();
        let epoch = w.epoch.get() + 1;
        w.epoch.set(epoch);
        let cancel = w.scope.token().child_token();
        w.cancel.replace(cancel.clone()).cancel();
        w.load_state.set(LoadState::Local);
        self.close_inline_edit();
        self.dismiss_popovers();
        self.clear_external_notice();
        self.changed();
        self.background(
            "Open image folder",
            {
                let sort = w.prefs.state().with_untracked(|p| p.catalog_sort);
                move || Ok(catalog::scan_folder_with_sort(&dir, sort, &cancel)?)
            },
            move |result| {
                if self.window().epoch.get() != epoch {
                    return;
                }
                self.window().load_state.set(LoadState::Idle);
                match result {
                    Ok(mut catalog) => {
                        let current_sort = self
                            .window()
                            .prefs
                            .state()
                            .with_untracked(|p| p.catalog_sort);
                        catalog.set_sort(current_sort);
                        if let Some(first) = catalog.current_path().cloned() {
                            self.request(Pending::Open {
                                origin: Origin::LocalFile {
                                    path: first,
                                    stamp: None,
                                },
                                catalog: Some(catalog),
                            });
                        } else {
                            if self.read(|s| s.doc.is_none()) {
                                self.probe_clipboard();
                            }
                            notifications::info(text("empty-folder"));
                        }
                    }
                    Err(error) => {
                        if self.read(|s| s.doc.is_none()) {
                            self.probe_clipboard();
                        }
                        self.error(error);
                    }
                }
                self.changed();
            },
        );
    }

    pub(super) fn load(self, origin: Origin) {
        self.load_with_catalog(origin, None);
    }

    pub(super) fn load_with_catalog(self, origin: Origin, prescanned: Option<CatalogState>) {
        let w = self.window();
        let epoch = w.epoch.get() + 1;
        w.epoch.set(epoch);
        let cancel = w.scope.token().child_token();
        w.cancel.replace(cancel.clone()).cancel();
        self.pause_playback();
        w.load_state.set(if origin.path().is_some() {
            LoadState::Local
        } else {
            LoadState::Memory
        });
        self.close_inline_edit();
        self.dismiss_popovers();
        self.clear_external_notice();
        self.changed();
        self.background(
            "Decode image",
            move || {
                let (image, warning) =
                    match decode_origin(&origin, DecodeLimits::default(), &cancel) {
                        Ok(image) => (image, None),
                        Err(
                            err @ (engine::Error::TooLarge { .. }
                            | engine::Error::DimensionsTooLarge { .. }),
                        ) => (
                            decode_preview(&origin, 2048, DecodeLimits::default(), &cancel)?,
                            Some(err.to_string()),
                        ),
                        Err(e) => return Err(e.into()),
                    };
                let tags = image
                    .origin
                    .path()
                    .map(metadata::load_tags)
                    .unwrap_or_default();
                Ok((image, tags, warning))
            },
            move |result| {
                if self.window().epoch.get() != epoch {
                    return;
                }
                self.window().load_state.set(LoadState::Idle);
                match result {
                    Ok((image, tags, warning)) => {
                        let path = image.origin.path().map(ToOwned::to_owned);
                        let meta = MetadataState::from_bundle(image.metadata.clone(), tags);
                        let scan = self.change(|s| {
                            let reuse = if let Some(mut catalog) = prescanned {
                                if let Some(target) = path.as_deref() {
                                    let _ = catalog.select_path(target);
                                }
                                s.catalog = catalog;
                                true
                            } else {
                                path.as_deref()
                                    .is_some_and(|target| s.catalog.select_path(target))
                            };
                            if !reuse {
                                s.catalog = CatalogState::default();
                            }
                            s.clear_document();
                            let doc = DocumentState::from_decoded(image);
                            if !doc.supports_editing() && s.tool.tool.requires_editing() {
                                s.tool.set_tool(ToolMode::Pan, &mut s.history);
                            }
                            s.doc = Some(doc);
                            s.metadata = Some(meta);
                            !reuse
                        });
                        let w = self.window();
                        w.clipboard.replace(ClipboardBannerState::Idle);
                        self.stop_playback();
                        if let Some(error) = warning {
                            notifications::warning(t_untracked!(
                                "toast-preview-fallback",
                                error = error
                            ));
                        }
                        self.catalog_changed();
                        if scan {
                            self.scan(path);
                        } else {
                            self.sync_directory_watch();
                            self.prefetch_neighbor_thumbnails();
                        }
                        self.fit();
                        self.render();
                        self.focus();
                        self.decode_animation_for_current(epoch);
                        self.flush_deferred_watch_rescan();
                    }
                    Err(e) => {
                        self.error(t_untracked!("toast-load-failed", error = e.to_string()));
                        self.flush_deferred_watch_rescan();
                    }
                }
                self.changed();
            },
        );
    }

    fn scan(self, path: Option<PathBuf>) {
        let Some(path) = path else {
            self.sync_directory_watch();
            return;
        };
        let w = self.window();
        let epoch = w.epoch.get();
        let cancel = w.cancel.borrow().clone();
        let sort = w.prefs.state().with_untracked(|p| p.catalog_sort);
        let target = path.clone();
        self.background(
            "Scan sibling images",
            move || Ok(catalog::scan_siblings_with_sort(&target, sort, &cancel)?),
            move |result| {
                if self.window().epoch.get() != epoch || self.path().as_ref() != Some(&path) {
                    return;
                }
                match result {
                    Ok(mut list) => {
                        let current_sort = self
                            .window()
                            .prefs
                            .state()
                            .with_untracked(|p| p.catalog_sort);
                        list.set_sort(current_sort);
                        self.change(|s| s.catalog = list);
                        self.catalog_changed();
                        self.sync_directory_watch();
                        self.prefetch_neighbor_thumbnails();
                    }
                    Err(e) => self.error(e),
                }
            },
        );
    }

    pub(super) fn set_catalog_sort(self, sort: crate::shared::sort::CatalogSort) {
        let w = self.window();
        if let Err(error) = w.prefs.edit(|p| p.catalog_sort = sort) {
            self.error(error);
        }
        let changed = self.change(|s| s.catalog.set_sort(sort));
        if changed {
            self.catalog_changed();
            self.prefetch_neighbor_thumbnails();
        }
    }

    pub(super) fn sync_directory_watch(self) {
        let target_dir = self.read(|s| s.catalog.directory.clone());
        let w = self.window();
        if w.directory_watch
            .borrow()
            .as_ref()
            .map(|active| &active.dir)
            == target_dir.as_ref()
        {
            return;
        }
        let _ = w.directory_watch.borrow_mut().take();
        w.deferred_watch_rescan.set(false);
        let watch_gen = w.watch_generation.get().wrapping_add(1);
        w.watch_generation.set(watch_gen);
        let Some(dir) = target_dir else {
            return;
        };
        let watch_owner = w.scope.named_child("Watch image directory");
        let watch_scope: Scope = (*watch_owner).clone();
        *w.directory_watch.borrow_mut() = Some(ActiveDirectoryWatch {
            dir: dir.clone(),
            owner: watch_owner,
            generation: watch_gen,
        });
        let cancel = watch_scope.token();
        let start_dir = dir.clone();
        let start_scope = watch_scope.clone();
        let watcher_scope = watch_scope.clone();
        self.local(async move {
            let started = start_scope
                .spawn_blocking_named("Start image directory watch", move || {
                    catalog::spawn_directory_watcher(start_dir, &watcher_scope)
                })
                .await;
            let mut watch = match started {
                Ok(Ok(watch)) => watch,
                Ok(Err(error)) => {
                    tracing::warn!(
                        path = %dir.display(),
                        error = %error,
                        "failed to start image directory watcher"
                    );
                    return;
                }
                Err(_) => return,
            };
            loop {
                enum Event {
                    Cancelled,
                    Batch(Option<catalog::WatchBatch>),
                }
                let ev = tokio::select! {
                    biased;
                    () = cancel.cancelled() => Event::Cancelled,
                    batch = watch.recv() => Event::Batch(batch),
                };
                match ev {
                    Event::Cancelled | Event::Batch(None) => break,
                    Event::Batch(Some(batch)) => {
                        self.reconcile_watch_batch(
                            dir.clone(),
                            watch_scope.clone(),
                            watch_gen,
                            batch,
                        )
                        .await;
                    }
                }
            }
        });
    }

    pub(super) fn flush_deferred_watch_rescan(self) {
        let w = self.window();
        if !w.deferred_watch_rescan.get() || w.busy.get_untracked() || self.is_loading_untracked() {
            return;
        }
        let active = w
            .directory_watch
            .borrow()
            .as_ref()
            .map(|watch| (watch.dir.clone(), (*watch.owner).clone(), watch.generation));
        let Some((dir, scope, watch_gen)) = active else {
            w.deferred_watch_rescan.set(false);
            return;
        };
        w.deferred_watch_rescan.set(false);
        self.local(async move {
            self.reconcile_watch_batch(dir, scope, watch_gen, catalog::WatchBatch::FullRescan)
                .await;
        });
    }

    async fn reconcile_watch_batch(
        self,
        watched_dir: PathBuf,
        watch_scope: Scope,
        watch_gen: u64,
        batch: catalog::WatchBatch,
    ) {
        let w = self.window();
        if w.watch_generation.get() != watch_gen
            || self.read(|s| s.catalog.directory.as_ref() != Some(&watched_dir))
        {
            return;
        }
        if w.busy.get_untracked() || self.is_loading_untracked() {
            w.deferred_watch_rescan.set(true);
            return;
        }
        let doc_epoch = w.epoch.get();
        let active_local = self.read(|s| match s.doc.as_ref().map(|d| &d.decoded.origin) {
            Some(Origin::LocalFile { path, stamp }) => Some((path.clone(), stamp.clone())),
            _ => None,
        });
        let sort = w.prefs.state().with_untracked(|p| p.catalog_sort);
        let cancel = watch_scope.token().child_token();
        enum CatalogUpdate {
            Full(CatalogState),
            Delta(Vec<(PathBuf, Option<catalog::CatalogEntry>)>),
        }
        enum ActiveDiskStatus {
            None,
            Unchanged,
            Modified(FileStamp),
            Deleted,
        }
        let active_path_for_bg = active_local.as_ref().map(|(path, _)| path.clone());
        let active_stamp_for_bg = active_local.as_ref().and_then(|(_, stamp)| stamp.clone());
        let watched_for_bg = watched_dir.clone();
        let fonts = Gds::try_current()
            .map(|app| app.fonts())
            .unwrap_or_default();
        let job =
            watch_scope.spawn_blocking_named("Reconcile watched image directory", move || {
                fonts.scope(
                    move || -> anyhow::Result<(CatalogUpdate, ActiveDiskStatus)> {
                        let update = match batch {
                            catalog::WatchBatch::FullRescan => {
                                let scanned = if let Some(active) = active_path_for_bg.as_deref() {
                                    catalog::scan_siblings_with_sort(active, sort, &cancel)?
                                } else {
                                    catalog::scan_folder_with_sort(&watched_for_bg, sort, &cancel)?
                                };
                                CatalogUpdate::Full(scanned)
                            }
                            catalog::WatchBatch::Paths(paths) => {
                                let entries = paths
                                    .into_iter()
                                    .filter(|path| path.parent() == Some(watched_for_bg.as_path()))
                                    .map(|path| {
                                        let entry = catalog::inspect_entry(&path);
                                        (path, entry)
                                    })
                                    .collect();
                                CatalogUpdate::Delta(entries)
                            }
                        };
                        let disk_status = match active_path_for_bg.as_deref() {
                            None => ActiveDiskStatus::None,
                            Some(active) => match FileStamp::capture(active) {
                                Ok(disk_stamp) => {
                                    if active_stamp_for_bg.as_ref() == Some(&disk_stamp) {
                                        ActiveDiskStatus::Unchanged
                                    } else {
                                        ActiveDiskStatus::Modified(disk_stamp)
                                    }
                                }
                                Err(engine::Error::Io { source, .. })
                                    if source.kind() == std::io::ErrorKind::NotFound =>
                                {
                                    ActiveDiskStatus::Deleted
                                }
                                Err(_) => ActiveDiskStatus::Unchanged,
                            },
                        };
                        Ok((update, disk_status))
                    },
                )
            });
        let Ok(Ok((update, disk_status))) = job.await else {
            return;
        };
        let w = self.window();
        if w.watch_generation.get() != watch_gen
            || self.read(|s| s.catalog.directory.as_ref() != Some(&watched_dir))
        {
            return;
        }
        if w.busy.get_untracked() || self.is_loading_untracked() {
            w.deferred_watch_rescan.set(true);
            return;
        }
        let current_sort = w.prefs.state().with_untracked(|p| p.catalog_sort);
        let active_path = self.path();
        let catalog_mutated = self.change(|s| match update {
            CatalogUpdate::Full(mut scanned) => {
                if scanned.sort != current_sort {
                    scanned.set_sort(current_sort);
                }
                if let Some(active) = active_path.as_deref() {
                    let _ = scanned.select_path(active);
                }
                let changed = s.catalog != scanned;
                s.catalog = scanned;
                changed
            }
            CatalogUpdate::Delta(items) => s.catalog.apply_delta(items),
        });
        if catalog_mutated {
            self.catalog_changed();
            self.prefetch_neighbor_thumbnails();
        }
        let current_local = self.read(|s| match s.doc.as_ref().map(|d| &d.decoded.origin) {
            Some(Origin::LocalFile { path, stamp }) => Some((path.clone(), stamp.clone())),
            _ => None,
        });
        if w.epoch.get() == doc_epoch && current_local == active_local {
            match disk_status {
                ActiveDiskStatus::None => {}
                ActiveDiskStatus::Unchanged => {
                    if w.external_notice.get_untracked() != ExternalFileNotice::None {
                        w.external_notice.set(ExternalFileNotice::None);
                    }
                }
                ActiveDiskStatus::Modified(stamp) => {
                    let notice = ExternalFileNotice::Modified { stamp };
                    let dismissed = w.dismissed_external_notice.borrow().as_ref() == Some(&notice);
                    if !dismissed && w.external_notice.get_untracked() != notice {
                        w.external_notice.set(notice);
                    }
                }
                ActiveDiskStatus::Deleted => {
                    let notice = ExternalFileNotice::Deleted;
                    let dismissed = w.dismissed_external_notice.borrow().as_ref() == Some(&notice);
                    if !dismissed && w.external_notice.get_untracked() != notice {
                        w.external_notice.set(notice);
                    }
                }
            }
        }
    }

    pub(super) fn prefetch_neighbor_thumbnails(self) {
        let sources = self.read(|s| {
            let Some(center) = s.catalog.current_index else {
                return Vec::new();
            };
            if s.catalog.entries.is_empty() {
                return Vec::new();
            }
            // Enqueue farthest neighbors first so the cache's LIFO queue pops nearest items first.
            let mut sources = Vec::with_capacity(PREFETCH_RADIUS * 2 + 1);
            for offset in (1..=PREFETCH_RADIUS).rev() {
                if let Some(entry) = s.catalog.entry_at(center + offset) {
                    sources.push(inspection_source(&entry.path, &entry.meta));
                }
                if let Some(prev_idx) = center.checked_sub(offset)
                    && let Some(entry) = s.catalog.entry_at(prev_idx)
                {
                    sources.push(inspection_source(&entry.path, &entry.meta));
                }
            }
            if let Some(entry) = s.catalog.entry_at(center) {
                sources.push(inspection_source(&entry.path, &entry.meta));
            }
            sources
        });
        let cache = &self.window().cache;
        for source in sources {
            let already_ready = cache
                .peek(&source)
                .is_some_and(|snap| matches!(snap.thumbnail, InspectionState::Ready(_)));
            if !already_ready {
                let _ = cache.request(&source, InspectionRequest::Thumbnail);
            }
        }
    }

    pub(super) fn probe_clipboard(self) {
        let w = self.window();
        let previous = {
            let mut slot = w.clipboard.borrow_mut();
            match &*slot {
                ClipboardBannerState::Probing => return,
                ClipboardBannerState::Offered(offer) => {
                    let prev = Some(offer.clone());
                    *slot = ClipboardBannerState::Probing;
                    prev
                }
                ClipboardBannerState::Idle | ClipboardBannerState::Dismissed => {
                    *slot = ClipboardBannerState::Probing;
                    None
                }
            }
        };
        let epoch = w.epoch.get();
        self.local(async move {
            struct RestoreOnCancel {
                workspace: Rc<Workspace>,
                previous: Option<ClipboardOfferKind>,
            }
            impl Drop for RestoreOnCancel {
                fn drop(&mut self) {
                    let mut slot = self.workspace.clipboard.borrow_mut();
                    if matches!(*slot, ClipboardBannerState::Probing) {
                        *slot = self
                            .previous
                            .take()
                            .map_or(ClipboardBannerState::Idle, ClipboardBannerState::Offered);
                    }
                }
            }
            let _guard = RestoreOnCancel {
                workspace: Rc::clone(&w),
                previous: previous.clone(),
            };
            let offer = clipboard::probe_offer(w.scope.clone()).await;
            if w.epoch.get() != epoch || self.read(|s| s.doc.is_some()) {
                let mut slot = w.clipboard.borrow_mut();
                if matches!(*slot, ClipboardBannerState::Probing) {
                    *slot = ClipboardBannerState::Idle;
                }
                return;
            }
            let changed = previous != offer;
            let next = offer.map_or(ClipboardBannerState::Idle, ClipboardBannerState::Offered);
            {
                let mut slot = w.clipboard.borrow_mut();
                if matches!(*slot, ClipboardBannerState::Probing) {
                    *slot = next;
                }
            }
            if changed {
                self.changed();
            }
        });
    }

    pub(super) fn open_clipboard(self) {
        let w = self.window();
        w.clipboard.replace(ClipboardBannerState::Idle);
        let epoch = w.epoch.get();
        self.local(async move {
            let origin = clipboard::read_origin(w.scope.clone()).await;
            if w.epoch.get() != epoch {
                return;
            }
            match origin {
                Ok(Some(origin)) => self.request(Pending::Open {
                    origin,
                    catalog: None,
                }),
                Ok(None) => self.error(text("clipboard-empty")),
                Err(e) => self.error(t_untracked!(
                    "toast-clipboard-open-failed",
                    error = e.to_string()
                )),
            }
        });
    }

    fn initial_picker_directory(self) -> Option<PathBuf> {
        let w = self.window();
        self.read(|s| match s.doc.as_ref().map(|d| &d.decoded.origin) {
            Some(Origin::LocalFile { path, .. }) => path.parent().map(ToOwned::to_owned),
            Some(Origin::Memory { .. }) => w
                .workflow
                .output
                .as_deref()
                .and_then(Path::parent)
                .map(ToOwned::to_owned),
            None => None,
        })
    }

    pub(super) fn pick(self, command: Command) {
        let w = self.window();
        if w.busy.get_untracked() {
            return;
        }
        let directory = self.initial_picker_directory();
        let mode = match command {
            Command::Open => PickMode::OpenImage { directory },
            Command::OpenFolder => PickMode::OpenFolder { directory },
            _ => return,
        };
        let is_folder = command == Command::OpenFolder;
        let title = command.label_untracked();
        let parent_window = self.open_context().parent_window;
        let cancel = w.scope.token();
        let task = w.scope.spawn_named("Choose image path", async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(None),
                result = desktop_actions::pick_path(title, mode, parent_window) => result,
            }
        });
        let epoch = w.epoch.get();
        self.local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity);
            if w.epoch.get() != epoch {
                return;
            }
            match result {
                Ok(Some(dir)) if is_folder => self.open_directory(dir),
                Ok(Some(path)) => self.open_path(path),
                Ok(None) => {}
                Err(e) => self.error(e),
            }
        });
    }

    pub(super) fn copy(self) {
        self.flush_text();
        self.cancel_gesture();
        let w = self.window();
        let Some((plan, is_region)) = self.read(|s| {
            let doc = s.doc.as_ref()?;
            let prefs = w.prefs.snapshot();
            if let Some(region) = s.tool.staged_crop {
                Some((
                    export::build_clipboard_region_plan(doc, region, s.metadata.as_ref(), &prefs),
                    true,
                ))
            } else {
                Some((
                    export::build_clipboard_plan(doc, s.metadata.as_ref(), &prefs),
                    false,
                ))
            }
        }) else {
            return;
        };
        w.busy.set(true);
        let encode = self.spawn_blocking("Encode clipboard image", move || {
            Ok(export::execute_clipboard_blocking(plan)?)
        });
        self.local(async move {
            let result = match encode.await {
                Ok(bytes) => clipboard::write_png(bytes).await,
                Err(e) => Err(e),
            };
            w.busy.set(false);
            self.flush_deferred_watch_rescan();
            match result {
                Ok(()) => {
                    self.notice(text(if is_region {
                        "toast-copy-region-success"
                    } else {
                        "toast-copy-success"
                    }));
                    if !is_region && w.workflow.early_exit {
                        Gds::current().tasks().request_quit();
                    }
                }
                Err(e) => {
                    self.error(t_untracked!("toast-copy-failed", error = e.to_string()));
                }
            }
        });
    }

    pub(super) fn save(self) {
        let w = self.window();
        let target = self.read(|s| {
            let doc = s.doc.as_ref()?;
            if doc.decoded.is_preview_downscaled {
                return None;
            }
            let would_flatten_animation = doc.has_unbaked_ops() && doc.is_animated_media();
            match &doc.decoded.origin {
                Origin::LocalFile { path, .. }
                    if doc.format().capabilities().can_encode && !would_flatten_animation =>
                {
                    Some(path.clone())
                }
                Origin::Memory { .. } => w.workflow.output.clone(),
                Origin::LocalFile { .. } => None,
            }
        });
        if let Some(path) = target {
            self.save_to(path);
        } else {
            self.open_export_dialog(true);
        }
    }

    pub(super) fn export_with_options(
        self,
        options: export::ExportOptions,
        cached: Option<CachedExport>,
    ) {
        let w = self.window();
        if w.busy.get_untracked() || self.is_loading_untracked() || w.export_picker_active.get() {
            return;
        }
        let attach_on_save = w.export_attach_on_save.replace(false);
        let directory = self.initial_picker_directory();
        let Some(suggested_name) = self.read(|s| {
            s.doc
                .as_ref()
                .map(|d| export::suggested_export_filename(d, options.format))
        }) else {
            return;
        };
        let title = Command::SaveAs.label_untracked();
        let parent_window = self.open_context().parent_window;
        w.export_picker_active.set(true);
        let cancel = w.scope.token();
        let task = w.scope.spawn_named("Choose export path", async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(None),
                result = desktop_actions::pick_path(
                    title,
                    PickMode::SaveImage {
                        suggested_name,
                        directory,
                    },
                    parent_window,
                ) => result,
            }
        });
        let epoch = w.epoch.get();
        self.local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity);
            w.export_picker_active.set(false);
            if w.epoch.get() != epoch {
                return;
            }
            match result {
                Ok(Some(path)) => self.write_export_to(path, options, cached, attach_on_save),
                Ok(None) => {}
                Err(e) => self.error(e),
            }
        });
    }

    pub(super) fn write_export_to(
        self,
        path: PathBuf,
        options: export::ExportOptions,
        cached: Option<CachedExport>,
        attach_on_save: bool,
    ) {
        let w = self.window();
        if w.busy.get_untracked() || self.is_loading_untracked() {
            return;
        }
        self.flush_text();
        self.cancel_gesture();
        if let Some(ext_format) = engine::source::Format::from_path(&path)
            && ext_format != options.format
        {
            self.report_save_error(
                engine::Error::UnsupportedOperation(
                    "destination file extension does not match export format",
                )
                .into(),
            );
            return;
        }
        let epoch = w.epoch.get();
        let Some((
            pixels,
            existing_exif,
            edits,
            strip_privacy_on_save,
            doc_edit_revision,
            tags,
            save_mode,
            same_file,
            adopt_into_doc,
            previous_dims,
        )) = self.read(|s| {
            let doc = s.doc.as_ref()?;
            let meta = s.metadata.as_ref()?;
            let is_memory = matches!(&doc.decoded.origin, Origin::Memory { .. });
            let same_file = matches!(
                &doc.decoded.origin,
                Origin::LocalFile { path: old, .. } if old == &path
            );
            let save_mode = match &doc.decoded.origin {
                Origin::LocalFile { path: old, stamp } if old == &path => SaveMode::Overwrite {
                    expected: stamp.clone(),
                },
                _ => SaveMode::SaveAs,
            };
            let adopt_into_doc =
                same_file || attach_on_save || (is_memory && options.resize.is_none());
            let tags = export::TagSavePlan {
                same_file_overwrite: same_file,
                tags_dirty: meta.tags_dirty,
                original_tags: meta.original_tags.clone(),
                edited_tags: meta.tags.clone(),
            };
            Some((
                export::PixelSource::from_document(doc),
                doc.decoded.metadata.raw_exif.clone(),
                meta.draft.normalized(),
                meta.strip_privacy_on_save,
                doc.edit_revision,
                tags,
                save_mode,
                same_file,
                adopt_into_doc,
                doc.output_dimensions(),
            ))
        })
        else {
            return;
        };
        let pre_encoded = cached.and_then(|entry| {
            (entry.epoch == epoch
                && entry.edit_revision == doc_edit_revision
                && entry.strip_privacy_on_save == strip_privacy_on_save
                && entry.edits == edits
                && entry.options == options)
                .then_some((entry.bytes, entry.rgba))
        });
        w.busy.set(true);
        let write_path = path.clone();
        self.background(
            "Export image",
            move || {
                let (bytes, materialized): (Arc<[u8]>, Option<Arc<image::RgbaImage>>) =
                    if let Some((cached_bytes, cached_rgba)) = pre_encoded {
                        let adopted_rgba = if adopt_into_doc {
                            if let Some((tw, th)) = options.resize
                                && (tw, th) != cached_rgba.dimensions()
                            {
                                let resized = engine::ops::apply_transform(
                                    &cached_rgba,
                                    &engine::ops::TransformSpec {
                                        resize: Some((tw, th)),
                                        ..Default::default()
                                    },
                                )?;
                                Some(Arc::new(resized))
                            } else {
                                Some(cached_rgba)
                            }
                        } else {
                            None
                        };
                        (cached_bytes, adopted_rgba)
                    } else {
                        let base_rgba = pixels.materialize_blocking()?;
                        let final_rgba = if let Some((tw, th)) = options.resize
                            && (tw, th) != base_rgba.dimensions()
                        {
                            Arc::new(engine::ops::apply_transform(
                                &base_rgba,
                                &engine::ops::TransformSpec {
                                    resize: Some((tw, th)),
                                    ..Default::default()
                                },
                            )?)
                        } else {
                            base_rgba
                        };
                        let encoded = export::encode_export_bytes_blocking(
                            &final_rgba,
                            &options,
                            existing_exif.as_deref(),
                            Some(&edits),
                            strip_privacy_on_save,
                        )?;
                        (Arc::from(encoded), adopt_into_doc.then_some(final_rgba))
                    };
                let (stamp, saved_tags) =
                    export::write_exported_bytes_blocking(&write_path, &bytes, save_mode, &tags)?;
                let bundle = if adopt_into_doc {
                    Some(inspect_bytes(&bytes, options.format, Some(stamp.size))?)
                } else {
                    None
                };
                let entry = if !same_file {
                    catalog::inspect_entry(&write_path)
                } else {
                    None
                };
                Ok((stamp, bytes, materialized, saved_tags, bundle, entry))
            },
            move |result| {
                w.busy.set(false);
                match result {
                    Ok((stamp, bytes, materialized, saved_tags, bundle, new_entry)) => {
                        let (catalog_updated, needs_scan, dims_changed) = self.change(|s| {
                            if adopt_into_doc
                                && let Some(doc) = &mut s.doc
                                && let Some(bundle) = bundle
                            {
                                let dims_changed = materialized
                                    .as_ref()
                                    .is_some_and(|img| img.dimensions() != previous_dims);
                                if let Some(rgba) = materialized {
                                    doc.apply_saved_pixels(rgba);
                                    s.history.clear();
                                    s.tool.selection.clear();
                                    s.tool.staged_crop = None;
                                } else {
                                    if doc.animation.is_some() {
                                        doc.decoded.rgba = Arc::clone(doc.active_frame_rgba());
                                        doc.animation = None;
                                        doc.frame_index = 0;
                                        doc.cache.complete = None;
                                    }
                                    doc.mark_clean();
                                }
                                doc.decoded.origin = Origin::LocalFile {
                                    path: path.clone(),
                                    stamp: Some(stamp.clone()),
                                };
                                doc.decoded.source_bytes = bytes;
                                doc.decoded.format = options.format;
                                doc.decoded.metadata = bundle.clone();
                                s.metadata = Some(MetadataState::from_bundle(bundle, saved_tags));
                                let cached =
                                    s.catalog
                                        .update_entry_meta(&path, stamp.size, stamp.modified)
                                        && s.catalog.select_path(&path);
                                (cached, !cached, dims_changed)
                            } else if let Some(entry) = new_entry
                                && s.catalog.directory.as_deref() == path.parent()
                            {
                                (s.catalog.upsert_entry(entry), false, false)
                            } else {
                                (false, false, false)
                            }
                        });
                        if adopt_into_doc {
                            self.stop_playback();
                            self.clear_external_notice();
                            if dims_changed {
                                self.fit();
                            }
                            self.render();
                        }
                        if needs_scan {
                            self.scan(Some(path.clone()));
                        } else if catalog_updated {
                            self.catalog_changed();
                            self.prefetch_neighbor_thumbnails();
                        }
                        self.changed();
                        self.notice(t_untracked!(
                            "toast-save-success",
                            path = path.display().to_string()
                        ));
                        self.flush_deferred_watch_rescan();
                        if w.workflow.copy_on_save {
                            self.copy();
                        } else if w.workflow.early_exit {
                            Gds::current().tasks().request_quit();
                        }
                    }
                    Err(e) => {
                        self.report_save_error(e);
                        self.flush_deferred_watch_rescan();
                    }
                }
            },
        );
    }

    fn report_save_error(self, error: anyhow::Error) {
        match error.downcast_ref::<engine::Error>() {
            Some(engine::Error::ExternalConflict(path)) => self.error(t_untracked!(
                "toast-save-conflict",
                path = path.display().to_string()
            )),
            _ => self.error(t_untracked!("toast-save-failed", error = error.to_string())),
        }
    }

    fn save_to(self, path: PathBuf) {
        let w = self.window();
        if w.busy.get_untracked() || self.is_loading_untracked() {
            return;
        }
        self.flush_text();
        self.cancel_gesture();
        let Some(plan) = self.read(|s| {
            let doc = s.doc.as_ref()?;
            let mode = match &doc.decoded.origin {
                Origin::LocalFile { path: old, stamp } if old == &path => SaveMode::Overwrite {
                    expected: stamp.clone(),
                },
                _ => SaveMode::SaveAs,
            };
            Some(export::build_save_plan(
                path.clone(),
                mode,
                doc,
                s.metadata.as_ref()?,
                &w.prefs.snapshot(),
            ))
        }) else {
            return;
        };
        w.busy.set(true);
        self.background(
            "Save image",
            move || {
                let out = export::execute_save_blocking(plan)?;
                let bundle = inspect_bytes(&out.source_bytes, out.format, Some(out.stamp.size))?;
                Ok((out, bundle))
            },
            move |result| {
                w.busy.set(false);
                match result {
                    Ok((out, bundle)) => {
                        let flattened_pixels = out.composited_rgba.is_some();
                        let cached = self.change(|s| {
                            let Some(doc) = &mut s.doc else { return false };
                            let cached = s.catalog.update_entry_meta(
                                &path,
                                out.stamp.size,
                                out.stamp.modified,
                            ) && s.catalog.select_path(&path);
                            if let Some(rgba) = out.composited_rgba {
                                doc.apply_saved_pixels(rgba);
                                s.history.clear();
                                s.tool.selection.clear();
                                s.tool.staged_crop = None;
                            } else {
                                doc.mark_clean();
                            }
                            doc.decoded.origin = Origin::LocalFile {
                                path: path.clone(),
                                stamp: Some(out.stamp),
                            };
                            doc.decoded.source_bytes = out.source_bytes;
                            doc.decoded.format = out.format;
                            doc.decoded.metadata = bundle.clone();
                            s.metadata = Some(MetadataState::from_bundle(bundle, out.saved_tags));
                            cached
                        });
                        if flattened_pixels {
                            self.stop_playback();
                        }
                        self.clear_external_notice();
                        if cached {
                            self.catalog_changed();
                        } else {
                            self.scan(Some(path.clone()));
                        }
                        self.render();
                        self.changed();
                        self.notice(t_untracked!(
                            "toast-save-success",
                            path = path.display().to_string()
                        ));
                        self.flush_deferred_watch_rescan();
                        if w.workflow.copy_on_save {
                            self.copy();
                        } else if w.workflow.early_exit {
                            Gds::current().tasks().request_quit();
                        }
                    }
                    Err(e) => {
                        self.report_save_error(e);
                        self.flush_deferred_watch_rescan();
                    }
                }
            },
        );
    }

    pub(super) fn rename(self, name: String) {
        let w = self.window();
        let Some(old) = self.path() else { return };
        self.close_rename();
        w.busy.set(true);
        self.background(
            "Rename image",
            move || Ok(desktop_actions::rename(&old, &name)),
            move |result| {
                w.busy.set(false);
                match result {
                    Ok(Ok(Some(path))) => {
                        self.change(|s| {
                            if let Some(doc) = &mut s.doc
                                && let Origin::LocalFile { path: source, .. } =
                                    &mut doc.decoded.origin
                            {
                                if let Some(meta) = s.catalog.meta_for_path(source) {
                                    let meta = catalog::CatalogEntryMeta::new(
                                        &path,
                                        meta.bytes,
                                        meta.modified,
                                    );
                                    s.catalog.rename_path(source, path.clone(), meta);
                                }
                                source.clone_from(&path);
                            }
                        });
                        if self.read(|s| s.catalog.current_path() != Some(&path)) {
                            self.scan(Some(path));
                        } else {
                            self.catalog_changed();
                        }
                        self.changed();
                        self.notice(text("rename-done"));
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(RenameError::InvalidName)) => {
                        notifications::warning(text("rename-error-invalid"));
                    }
                    Ok(Err(RenameError::AlreadyExists(existing))) => {
                        notifications::warning(t_untracked!(
                            "toast-rename-exists",
                            name = existing
                        ));
                    }
                    Ok(Err(RenameError::Io(e))) => {
                        self.error(t_untracked!("toast-rename-failed", error = e.to_string()));
                    }
                    Err(e) => {
                        self.error(t_untracked!("toast-rename-failed", error = e.to_string()));
                    }
                }
                self.focus();
                self.flush_deferred_watch_rescan();
            },
        );
    }

    pub(super) fn trash(self, path: PathBuf) {
        let w = self.window();
        self.pause_playback();
        w.busy.set(true);
        let source = path.clone();
        self.background(
            "Move image to Trash",
            move || {
                let invalidation =
                    gds::service::file_inspection::ThumbnailInvalidation::capture(&source);
                trash::delete(source)?;
                invalidation.invalidate();
                Ok(())
            },
            move |result| {
                w.busy.set(false);
                match result {
                    Ok(()) => {
                        let next = self.change(|s| {
                            let next = s.catalog.remove_path(&path);
                            if next.is_none() {
                                s.catalog = CatalogState::default();
                            }
                            s.clear_document();
                            next
                        });
                        w.epoch.set(w.epoch.get() + 1);
                        self.stop_playback();
                        self.close_inline_edit();
                        self.clear_external_notice();
                        self.catalog_changed();
                        self.changed();
                        self.repaint();
                        if let Some(next) = next {
                            self.load(Origin::LocalFile {
                                path: next,
                                stamp: None,
                            });
                        } else {
                            self.sync_directory_watch();
                            w.clipboard.replace(ClipboardBannerState::Idle);
                            self.probe_clipboard();
                        }
                        self.notice(t_untracked!(
                            "toast-trash-success",
                            path = path.display().to_string()
                        ));
                    }
                    Err(e) => {
                        self.error(t_untracked!("toast-trash-failed", error = e.to_string()));
                        self.flush_deferred_watch_rescan();
                    }
                }
            },
        );
    }

    fn open_context(self) -> gds::service::desktop::OpenContext {
        gds::service::desktop::OpenContext::default()
    }

    pub(super) fn reveal_in_files(self) {
        let Some(path) = self.path() else { return };
        let context = self.open_context();
        let job = self
            .window()
            .scope
            .spawn_named("Reveal image in file manager", async move {
                gds::service::desktop::file_manager::show_items(
                    &[path],
                    context.activation_token.as_deref().unwrap_or(""),
                )
                .await?;
                anyhow::Ok(())
            });
        self.local(async move {
            if let Err(e) = job
                .await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity)
            {
                self.error(t_untracked!("error-reveal-failed", error = e.to_string()));
            }
        });
    }

    pub(super) fn open_with_chooser(self) {
        let Some(path) = self.path() else { return };
        let context = self.open_context();
        let scope = self.window().scope.clone();
        let desktop_scope = scope.clone();
        let cancel = scope.token();
        let job = scope.spawn_named("Open image with chooser", async move {
            use gds::service::desktop::{Desktop, OpenMode};
            let desktop = Desktop::new(desktop_scope);
            tokio::select! {
                biased;
                () = cancel.cancelled() => anyhow::Ok(()),
                result = desktop.open_file_with_context(&path, OpenMode::ChooseApplication, context) => {
                    result?;
                    anyhow::Ok(())
                }
            }
        });
        self.local(async move {
            if let Err(e) = job
                .await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity)
            {
                self.error(t_untracked!(
                    "error-open-with-failed",
                    error = e.to_string()
                ));
            }
        });
    }

    pub(super) fn strip(self) {
        self.flush_text();
        self.cancel_gesture();
        let staged = self.change(|s| {
            let meta = s.metadata.as_mut()?;
            metadata_edit::clear_privacy_in_draft(meta);
            Some(())
        });
        if staged.is_some() {
            self.changed();
            self.notice(text("toast-metadata-draft-cleared"));
        }
    }
}
