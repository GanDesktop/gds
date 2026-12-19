//! Process-shared filesystem watcher multiplexer.
//!
//! All `notify` watches across GDS share a single lazily spawned
//! [`RecommendedWatcher`] OS thread. Canonicalized paths are ref-counted so
//! multiple subscribers watching the same directory (or symlink aliases to it)
//! never collide on `inotify` watch descriptors, and the underlying OS thread
//! exits automatically whenever active watches drop to zero.

mod dispatch;

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock},
};

use dispatch::{DispatchTable, DispatchWatch, Subscriber, dispatch_event};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SubId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PathIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    is_dir: bool,
}

impl PathIdentity {
    fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Some(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            Some(Self {
                is_dir: metadata.is_dir(),
            })
        }
    }
}

/// A single watch entry requested for a [`WatchSubscription`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchRequest {
    pub path: PathBuf,
    pub mode: RecursiveMode,
    pub required: bool,
}

#[derive(Clone, Debug)]
struct DesiredWatch {
    mode: RecursiveMode,
    required: bool,
    aliases: Vec<PathBuf>,
    identity: Option<PathIdentity>,
}

#[derive(Clone, Debug)]
struct SubWatch {
    mode: RecursiveMode,
    aliases: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug)]
struct WatchedDir {
    non_recursive_refs: usize,
    recursive_refs: usize,
    identity: Option<PathIdentity>,
}

impl WatchedDir {
    fn new(identity: Option<PathIdentity>) -> Self {
        Self {
            non_recursive_refs: 0,
            recursive_refs: 0,
            identity,
        }
    }

    fn effective_mode(&self) -> RecursiveMode {
        if self.recursive_refs > 0 {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        }
    }

    fn add_ref(&mut self, mode: RecursiveMode) {
        match mode {
            RecursiveMode::NonRecursive => self.non_recursive_refs += 1,
            RecursiveMode::Recursive => self.recursive_refs += 1,
        }
    }

    fn remove_ref(&mut self, mode: RecursiveMode) {
        match mode {
            RecursiveMode::NonRecursive => {
                self.non_recursive_refs = self.non_recursive_refs.saturating_sub(1);
            }
            RecursiveMode::Recursive => {
                self.recursive_refs = self.recursive_refs.saturating_sub(1);
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.non_recursive_refs == 0 && self.recursive_refs == 0
    }
}

struct ControlState {
    watcher: Option<RecommendedWatcher>,
    watched: HashMap<PathBuf, WatchedDir>,
    subscriptions: HashMap<SubId, BTreeMap<PathBuf, SubWatch>>,
    next_id: u64,
}

impl Default for ControlState {
    fn default() -> Self {
        Self {
            watcher: None,
            watched: HashMap::new(),
            subscriptions: HashMap::new(),
            next_id: 1,
        }
    }
}

struct HubInner {
    // Lock order is strictly `control -> dispatch`. The notify callback thread
    // only ever acquires `dispatch.read()` and drops it before invoking callbacks.
    dispatch: Arc<RwLock<DispatchTable>>,
    control: Mutex<ControlState>,
}

/// Ref-counted hub multiplexing filesystem watches onto a single platform watcher thread.
pub struct WatchHub {
    inner: Arc<HubInner>,
}

impl Default for WatchHub {
    fn default() -> Self {
        Self::new()
    }
}

impl WatchHub {
    /// Creates an isolated watcher hub (primarily for unit tests).
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(HubInner {
                dispatch: Arc::new(RwLock::new(DispatchTable::default())),
                control: Mutex::new(ControlState::default()),
            }),
        }
    }

    /// Registers a subscriber callback on this hub.
    ///
    /// No OS watcher thread is spawned until the subscription installs at least
    /// one active watch.
    pub fn subscribe(
        &self,
        callback: impl Fn(Result<&notify::Event, &notify::Error>) + Send + Sync + 'static,
    ) -> WatchSubscription {
        let id = {
            let mut control = self.inner.control.lock().expect("watch hub control lock");
            let id = SubId(control.next_id);
            control.next_id += 1;
            let mut dispatch = self
                .inner
                .dispatch
                .write()
                .expect("watch hub dispatch lock");
            dispatch.subscribers.insert(
                id,
                Subscriber {
                    watches: Vec::new(),
                    callback: Arc::new(callback),
                },
            );
            id
        };
        WatchSubscription {
            hub: Arc::clone(&self.inner),
            id,
        }
    }

    /// Reports whether the hub currently holds a live platform watcher thread.
    #[must_use]
    pub fn has_active_watcher(&self) -> bool {
        self.inner
            .control
            .lock()
            .expect("watch hub control lock")
            .watcher
            .is_some()
    }

    #[cfg(test)]
    pub(super) fn active_watch_count(&self) -> usize {
        self.inner
            .control
            .lock()
            .expect("watch hub control lock")
            .watched
            .len()
    }

    #[cfg(test)]
    pub(super) fn effective_mode(&self, path: &Path) -> Option<RecursiveMode> {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.inner
            .control
            .lock()
            .expect("watch hub control lock")
            .watched
            .get(&canon)
            .map(WatchedDir::effective_mode)
    }
}

/// Returns the process-wide shared watcher hub.
#[must_use]
pub fn shared_hub() -> &'static WatchHub {
    static HUB: OnceLock<WatchHub> = OnceLock::new();
    HUB.get_or_init(WatchHub::new)
}

/// Handle representing one subscriber's registered watches on a [`WatchHub`].
///
/// Dropping this handle unregisters the subscriber, decrements ref-counts on
/// its watched paths, and stops the shared OS watcher thread if no watches remain.
pub struct WatchSubscription {
    hub: Arc<HubInner>,
    id: SubId,
}

impl WatchSubscription {
    /// Atomically replaces this subscription's watched paths.
    ///
    /// Returns all requested paths whose canonical targets are now actively watched.
    /// Missing paths (`PathNotFound`) and non-required errors other than
    /// `MaxFilesWatch` are logged and skipped.
    ///
    /// # Errors
    /// Reports a `notify::Error` when creating the platform watcher fails, when a
    /// `required` watch fails, or when `MaxFilesWatch` occurs. On error, newly
    /// added or upgraded watches from this attempt are rolled back and the
    /// previous valid watch set is kept intact.
    pub fn replace_watches(&mut self, requests: Vec<WatchRequest>) -> notify::Result<Vec<PathBuf>> {
        self.replace_watches_inner(requests, false, |watcher, path, mode| {
            watcher.watch(path, mode)
        })
    }

    /// Atomically replaces this subscription's watched paths, failing only if no
    /// requested path could be watched and at least one failed with a non-`PathNotFound`
    /// error (or if watcher creation / `MaxFilesWatch` fails).
    ///
    /// # Errors
    /// Reports a `notify::Error` when creating the platform watcher fails, on
    /// `MaxFilesWatch`, or when zero paths become active and a non-`PathNotFound`
    /// error was encountered. The previous valid watch set is kept intact on error.
    pub fn replace_watches_requiring_any(
        &mut self,
        requests: Vec<WatchRequest>,
    ) -> notify::Result<Vec<PathBuf>> {
        self.replace_watches_inner(requests, true, |watcher, path, mode| {
            watcher.watch(path, mode)
        })
    }

    pub(super) fn replace_watches_with(
        &mut self,
        requests: Vec<WatchRequest>,
        watch_fn: impl FnMut(&mut RecommendedWatcher, &Path, RecursiveMode) -> notify::Result<()>,
    ) -> notify::Result<Vec<PathBuf>> {
        self.replace_watches_inner(requests, false, watch_fn)
    }

    fn replace_watches_inner(
        &mut self,
        requests: Vec<WatchRequest>,
        require_any: bool,
        mut watch_fn: impl FnMut(&mut RecommendedWatcher, &Path, RecursiveMode) -> notify::Result<()>,
    ) -> notify::Result<Vec<PathBuf>> {
        // Resolve symlinks and stat inodes outside the hub control lock.
        let desired = merge_requests(requests);

        let (result, retired_watcher) = {
            let mut control = self.hub.control.lock().expect("watch hub control lock");
            let prev_sub = control
                .subscriptions
                .get(&self.id)
                .cloned()
                .unwrap_or_default();

            let mut created_watcher = false;
            if control.watcher.is_none() && !desired.is_empty() {
                let dispatch = Arc::clone(&self.hub.dispatch);
                let watcher = notify::recommended_watcher(move |event| {
                    dispatch_event(&dispatch, event);
                })?;
                control.watcher = Some(watcher);
                created_watcher = true;
            }

            let mut next_sub: BTreeMap<PathBuf, SubWatch> = BTreeMap::new();
            let mut undo: Vec<UndoStep> = Vec::new();
            let mut last_skipped_error: Option<notify::Error> = None;
            let mut fatal_error: Option<notify::Error> = None;

            for (canon_path, req) in desired {
                let in_prev = prev_sub.contains_key(&canon_path);
                let step_outcome = apply_desired_watch(
                    &mut control,
                    &canon_path,
                    &req,
                    in_prev,
                    require_any,
                    &mut watch_fn,
                    &mut undo,
                );
                match step_outcome {
                    StepOutcome::Active => {
                        next_sub.insert(
                            canon_path,
                            SubWatch {
                                mode: req.mode,
                                aliases: req.aliases,
                            },
                        );
                    }
                    StepOutcome::Skipped(err) => {
                        if let Some(error) = err {
                            last_skipped_error = Some(error);
                        }
                    }
                    StepOutcome::Fatal(error) => {
                        fatal_error = Some(error);
                        break;
                    }
                }
            }

            if fatal_error.is_none()
                && require_any
                && next_sub.is_empty()
                && let Some(error) = last_skipped_error
            {
                fatal_error = Some(error);
            }

            if let Some(error) = fatal_error {
                rollback(&mut control, undo);
                let retired = if created_watcher && control.watched.is_empty() {
                    control.watcher.take()
                } else {
                    None
                };
                (Err(error), retired)
            } else {
                reconcile_previous_refs(&mut control, prev_sub, &next_sub);

                let active_paths: Vec<PathBuf> = next_sub
                    .values()
                    .flat_map(|watch| watch.aliases.iter().cloned())
                    .collect();
                let dispatch_watches: Vec<DispatchWatch> = next_sub
                    .iter()
                    .map(|(canon_path, watch)| DispatchWatch {
                        canon_path: canon_path.clone(),
                        mode: watch.mode,
                        aliases: watch.aliases.clone(),
                    })
                    .collect();

                if next_sub.is_empty() {
                    control.subscriptions.remove(&self.id);
                } else {
                    control.subscriptions.insert(self.id, next_sub);
                }

                {
                    let mut dispatch = self.hub.dispatch.write().expect("watch hub dispatch lock");
                    if let Some(subscriber) = dispatch.subscribers.get_mut(&self.id) {
                        subscriber.watches = dispatch_watches;
                    }
                }

                let retired = if control.watched.is_empty() {
                    control.watcher.take()
                } else {
                    None
                };
                (Ok(active_paths), retired)
            }
        };

        // Drop the OS watcher outside the control lock so joining its thread cannot deadlock.
        drop(retired_watcher);
        result
    }
}

impl Drop for WatchSubscription {
    fn drop(&mut self) {
        let retired_watcher = {
            let mut control = self.hub.control.lock().expect("watch hub control lock");
            {
                let mut dispatch = self.hub.dispatch.write().expect("watch hub dispatch lock");
                dispatch.subscribers.remove(&self.id);
            }
            if let Some(prev_sub) = control.subscriptions.remove(&self.id) {
                release_watches(&mut control, prev_sub);
            }
            if control.watched.is_empty() {
                control.watcher.take()
            } else {
                None
            }
        };
        drop(retired_watcher);
    }
}

enum UndoStep {
    Inserted {
        canon_path: PathBuf,
    },
    Updated {
        canon_path: PathBuf,
        prev_entry: WatchedDir,
        prev_mode: RecursiveMode,
        rebound_or_upgraded: bool,
    },
}

enum StepOutcome {
    Active,
    Skipped(Option<notify::Error>),
    Fatal(notify::Error),
}

fn apply_desired_watch(
    control: &mut ControlState,
    canon_path: &Path,
    req: &DesiredWatch,
    in_prev: bool,
    require_any: bool,
    watch_fn: &mut impl FnMut(&mut RecommendedWatcher, &Path, RecursiveMode) -> notify::Result<()>,
    undo: &mut Vec<UndoStep>,
) -> StepOutcome {
    if let Some(&prev_entry) = control.watched.get(canon_path) {
        let prev_mode = prev_entry.effective_mode();
        let need_upgrade =
            req.mode == RecursiveMode::Recursive && prev_mode == RecursiveMode::NonRecursive;
        let need_rebind = prev_entry.identity != req.identity;

        if need_upgrade || need_rebind {
            let target_mode = if need_upgrade {
                RecursiveMode::Recursive
            } else {
                prev_mode
            };
            let Some(watcher) = control.watcher.as_mut() else {
                return StepOutcome::Fatal(notify::Error::generic("missing shared watcher"));
            };
            if need_rebind {
                let _ = watcher.unwatch(canon_path);
            }
            match watch_fn(watcher, canon_path, target_mode) {
                Ok(()) => {
                    undo.push(UndoStep::Updated {
                        canon_path: canon_path.to_path_buf(),
                        prev_entry,
                        prev_mode,
                        rebound_or_upgraded: true,
                    });
                    if let Some(entry) = control.watched.get_mut(canon_path) {
                        if !in_prev {
                            entry.add_ref(req.mode);
                        }
                        entry.identity = req.identity;
                    }
                    StepOutcome::Active
                }
                Err(error) => {
                    if need_rebind {
                        // Best-effort restore so other subscribers are not disturbed if the
                        // watch hook denied the call while the path remains accessible.
                        let _ = watcher.watch(canon_path, prev_mode);
                    }
                    classify_watch_error(canon_path, req.required, require_any, error)
                }
            }
        } else {
            if !in_prev {
                undo.push(UndoStep::Updated {
                    canon_path: canon_path.to_path_buf(),
                    prev_entry,
                    prev_mode,
                    rebound_or_upgraded: false,
                });
                if let Some(entry) = control.watched.get_mut(canon_path) {
                    entry.add_ref(req.mode);
                }
            }
            StepOutcome::Active
        }
    } else {
        let Some(watcher) = control.watcher.as_mut() else {
            return StepOutcome::Fatal(notify::Error::generic("missing shared watcher"));
        };
        match watch_fn(watcher, canon_path, req.mode) {
            Ok(()) => {
                let mut entry = WatchedDir::new(req.identity);
                entry.add_ref(req.mode);
                control.watched.insert(canon_path.to_path_buf(), entry);
                undo.push(UndoStep::Inserted {
                    canon_path: canon_path.to_path_buf(),
                });
                StepOutcome::Active
            }
            Err(error) => classify_watch_error(canon_path, req.required, require_any, error),
        }
    }
}

fn classify_watch_error(
    canon_path: &Path,
    required: bool,
    require_any: bool,
    error: notify::Error,
) -> StepOutcome {
    if matches!(error.kind, notify::ErrorKind::PathNotFound) {
        tracing::debug!(?canon_path, %error, "skipping vanished watch directory");
        return StepOutcome::Skipped(None);
    }
    if !required && !matches!(error.kind, notify::ErrorKind::MaxFilesWatch) {
        if require_any {
            tracing::debug!(?canon_path, %error, "skipping inaccessible watch directory");
        } else {
            tracing::warn!(?canon_path, %error, "skipping unwatched directory");
        }
        return StepOutcome::Skipped(Some(error));
    }
    StepOutcome::Fatal(error)
}

fn rollback(control: &mut ControlState, undo: Vec<UndoStep>) {
    for step in undo.into_iter().rev() {
        match step {
            UndoStep::Inserted { canon_path } => {
                control.watched.remove(&canon_path);
                if let Some(watcher) = control.watcher.as_mut() {
                    let _ = watcher.unwatch(&canon_path);
                }
            }
            UndoStep::Updated {
                canon_path,
                prev_entry,
                prev_mode,
                rebound_or_upgraded,
            } => {
                control.watched.insert(canon_path.clone(), prev_entry);
                if rebound_or_upgraded && let Some(watcher) = control.watcher.as_mut() {
                    let _ = watcher.unwatch(&canon_path);
                    let _ = watcher.watch(&canon_path, prev_mode);
                }
            }
        }
    }
}

fn downgrade_if_needed(
    watcher: Option<&mut RecommendedWatcher>,
    canon_path: &Path,
    entry: &mut WatchedDir,
    old_effective: RecursiveMode,
) {
    if old_effective == RecursiveMode::Recursive
        && entry.effective_mode() == RecursiveMode::NonRecursive
        && let Some(watcher) = watcher
    {
        let _ = watcher.unwatch(canon_path);
        if let Err(error) = watcher.watch(canon_path, RecursiveMode::NonRecursive) {
            tracing::debug!(?canon_path, %error, "failed to downgrade watch mode");
        }
        entry.identity = PathIdentity::of(canon_path);
    }
}

fn reconcile_previous_refs(
    control: &mut ControlState,
    prev_sub: BTreeMap<PathBuf, SubWatch>,
    next_sub: &BTreeMap<PathBuf, SubWatch>,
) {
    let mut removed = BTreeMap::new();
    for (canon_path, prev) in prev_sub {
        if let Some(next) = next_sub.get(&canon_path) {
            if prev.mode != next.mode
                && let Some(entry) = control.watched.get_mut(&canon_path)
            {
                let old_effective = entry.effective_mode();
                entry.remove_ref(prev.mode);
                entry.add_ref(next.mode);
                downgrade_if_needed(control.watcher.as_mut(), &canon_path, entry, old_effective);
            }
        } else {
            removed.insert(canon_path, prev);
        }
    }
    if !removed.is_empty() {
        release_watches(control, removed);
    }
}

fn release_watches(control: &mut ControlState, watches: BTreeMap<PathBuf, SubWatch>) {
    for (canon_path, sub_watch) in watches {
        let Some(entry) = control.watched.get_mut(&canon_path) else {
            continue;
        };
        let old_effective = entry.effective_mode();
        entry.remove_ref(sub_watch.mode);
        if entry.is_empty() {
            control.watched.remove(&canon_path);
            if let Some(watcher) = control.watcher.as_mut() {
                let _ = watcher.unwatch(&canon_path);
            }
        } else {
            downgrade_if_needed(control.watcher.as_mut(), &canon_path, entry, old_effective);
        }
    }
}

fn merge_requests(requests: Vec<WatchRequest>) -> BTreeMap<PathBuf, DesiredWatch> {
    let mut desired: BTreeMap<PathBuf, DesiredWatch> = BTreeMap::new();
    for req in requests {
        let canon_path = fs::canonicalize(&req.path).unwrap_or_else(|_| req.path.clone());
        match desired.get_mut(&canon_path) {
            Some(entry) => {
                if req.mode == RecursiveMode::Recursive {
                    entry.mode = RecursiveMode::Recursive;
                }
                entry.required |= req.required;
                if !entry.aliases.contains(&req.path) {
                    entry.aliases.push(req.path);
                }
            }
            None => {
                let identity = PathIdentity::of(&canon_path);
                desired.insert(
                    canon_path,
                    DesiredWatch {
                        mode: req.mode,
                        required: req.required,
                        aliases: vec![req.path],
                        identity,
                    },
                );
            }
        }
    }
    desired
}

#[cfg(test)]
mod tests;
