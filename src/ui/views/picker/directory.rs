//! Source-independent directory chooser built over reactive signals.

mod commands;
mod model;
mod table;
#[cfg(test)]
mod tests;
mod view;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};

pub use model::{Entry, Location, Page, Request};
pub use view::{
    DirectoryPickerDialog, DirectoryPickerDialogProps, DirectoryPickerView,
    DirectoryPickerViewProps,
};
use zgui::reactive::{LocalStorage, RwSignal, Signal, Task, prelude::*, spawn_local};

use crate::appearance::tokens::DataListStyle;
use model::{History, Navigation};
use table::DirectoryRows;

pub(crate) const MAX_PICKER_HEIGHT: f32 = 440.0;
pub(crate) const MIN_PICKER_HEIGHT: f32 = 200.0;
const SCROLL_PREFETCH_MARGIN: usize = 9;

/// Fixed row height in CSS pixels passed to [`zgui_ui::VirtualList`].
pub const ROW_HEIGHT: f32 = DataListStyle::ROW_HEIGHT;

/// Minimum filtered rows before pagination stops automatic prefetching (`20`).
pub const MIN_SCROLLABLE_ROWS: usize = (MAX_PICKER_HEIGHT as usize)
    .div_ceil(DataListStyle::ROW_HEIGHT as usize)
    + SCROLL_PREFETCH_MARGIN;

/// Remaining-row scroll-prefetch threshold kept strictly smaller than `SCROLL_PREFETCH_MARGIN`.
pub const TABLE_LOAD_MORE_THRESHOLD: usize = 5;

/// Asynchronous directory page loader; dropping the future cancels in-flight work.
pub type Loader = Rc<dyn Fn(Request) -> Pin<Box<dyn Future<Output = Result<Page, String>>>>>;

/// Pagination lifecycle attached to an already-loaded directory page.
#[derive(Clone, PartialEq, Eq)]
enum PaginationPhase {
    /// No pagination request is running; more rows may be fetched if `page.next_cursor.is_some()`.
    Idle,
    /// Appending the next page for the loaded directory.
    LoadingMore { request: Request },
    /// Appending the next page failed while preserving the already-loaded rows.
    Failed { request: Request, error: String },
}

/// Exclusive lifecycle phase of the directory picker's active location load.
#[derive(Clone, Default, PartialEq, Eq)]
enum LoadPhase {
    /// No directory has been loaded or requested yet, or an initial load was cancelled.
    #[default]
    Idle,
    /// Navigating to or refreshing a directory; retains `previous` so cancellation restores it.
    Loading {
        request: Request,
        previous: Option<Page>,
    },
    /// A directory page is loaded, together with its pagination status.
    Loaded {
        page: Page,
        pagination: PaginationPhase,
    },
    /// A navigation or refresh failed; retains retry metadata and any previous loaded page.
    Failed {
        request: Request,
        kind: Navigation,
        error: String,
        previous: Option<Page>,
    },
}

impl LoadPhase {
    fn active_page(&self) -> Option<&Page> {
        match self {
            Self::Idle => None,
            Self::Loading { previous, .. } => previous.as_ref(),
            Self::Loaded { page, .. } => Some(page),
            Self::Failed { previous, .. } => previous.as_ref(),
        }
    }

    fn into_active_page(self) -> Option<Page> {
        match self {
            Self::Idle => None,
            Self::Loading { previous, .. } => previous,
            Self::Loaded { page, .. } => Some(page),
            Self::Failed { previous, .. } => previous,
        }
    }

    fn is_loading(&self) -> bool {
        match self {
            Self::Loading { .. } => true,
            Self::Idle | Self::Loaded { .. } | Self::Failed { .. } => false,
        }
    }

    fn is_loading_more(&self) -> bool {
        match self {
            Self::Loaded {
                pagination: PaginationPhase::LoadingMore { .. },
                ..
            } => true,
            Self::Idle
            | Self::Loading { .. }
            | Self::Loaded {
                pagination: PaginationPhase::Idle | PaginationPhase::Failed { .. },
                ..
            }
            | Self::Failed { .. } => false,
        }
    }

    fn pending_request(&self) -> Option<Request> {
        match self {
            Self::Loading { request, .. } => Some(request.clone()),
            Self::Idle | Self::Loaded { .. } | Self::Failed { .. } => None,
        }
    }

    fn error(&self) -> Option<String> {
        match self {
            Self::Failed { error, .. } => Some(error.clone()),
            Self::Loaded {
                pagination: PaginationPhase::Failed { error, .. },
                ..
            } => Some(error.clone()),
            Self::Idle
            | Self::Loading { .. }
            | Self::Loaded {
                pagination: PaginationPhase::Idle | PaginationPhase::LoadingMore { .. },
                ..
            } => None,
        }
    }

    fn can_accept(&self) -> bool {
        match self {
            Self::Loaded {
                pagination: PaginationPhase::Idle | PaginationPhase::Failed { .. },
                ..
            } => true,
            Self::Idle
            | Self::Loading { .. }
            | Self::Loaded {
                pagination: PaginationPhase::LoadingMore { .. },
                ..
            }
            | Self::Failed { .. } => false,
        }
    }

    fn next_page_request(&self) -> Option<(String, String)> {
        match self {
            Self::Loaded {
                page,
                pagination: PaginationPhase::Idle,
            } => page
                .next_cursor
                .clone()
                .map(|cursor| (page.location.path.clone(), cursor)),
            Self::Idle
            | Self::Loading { .. }
            | Self::Loaded {
                pagination: PaginationPhase::LoadingMore { .. } | PaginationPhase::Failed { .. },
                ..
            }
            | Self::Failed { .. } => None,
        }
    }
}

#[derive(Clone, Copy)]
struct PickerSignals {
    phase: RwSignal<LoadPhase, LocalStorage>,
    rows: RwSignal<DirectoryRows, LocalStorage>,
    selected_index: RwSignal<Option<usize>, LocalStorage>,
    selected_path: RwSignal<Option<String>, LocalStorage>,
    editing_location: RwSignal<bool, LocalStorage>,
    address: RwSignal<String, LocalStorage>,
    filter: RwSignal<String, LocalStorage>,
    show_hidden: RwSignal<bool, LocalStorage>,
    can_back: RwSignal<bool, LocalStorage>,
    can_forward: RwSignal<bool, LocalStorage>,
    can_parent: RwSignal<bool, LocalStorage>,
}

impl PickerSignals {
    fn new() -> Self {
        Self {
            phase: RwSignal::new_local(LoadPhase::Idle),
            rows: RwSignal::new_local(DirectoryRows::default()),
            selected_index: RwSignal::new_local(None),
            selected_path: RwSignal::new_local(None),
            editing_location: RwSignal::new_local(false),
            address: RwSignal::new_local(String::new()),
            filter: RwSignal::new_local(String::new()),
            show_hidden: RwSignal::new_local(false),
            can_back: RwSignal::new_local(false),
            can_forward: RwSignal::new_local(false),
            can_parent: RwSignal::new_local(false),
        }
    }
}

struct InFlight {
    generation: u64,
    task: Task,
}

struct PickerRuntime {
    history: History,
    active_generation: u64,
    in_flight: Option<InFlight>,
}

struct DirectoryPickerInner {
    loader: Loader,
    signals: PickerSignals,
    runtime: RefCell<PickerRuntime>,
}

impl Drop for DirectoryPickerInner {
    fn drop(&mut self) {
        if let Some(in_flight) = self.runtime.get_mut().in_flight.take() {
            in_flight.task.cancel();
        }
    }
}

/// Reactive state controller backing [`DirectoryPickerView`].
#[derive(Clone)]
pub struct DirectoryPicker {
    inner: Rc<DirectoryPickerInner>,
}

impl DirectoryPicker {
    /// Creates a [`DirectoryPicker`] backed by async `loader` without starting an initial load yet.
    #[must_use]
    pub fn new(loader: Loader) -> Self {
        let runtime = PickerRuntime {
            history: History::default(),
            active_generation: 0,
            in_flight: None,
        };
        Self {
            inner: Rc::new(DirectoryPickerInner {
                loader,
                signals: PickerSignals::new(),
                runtime: RefCell::new(runtime),
            }),
        }
    }

    /// Creates a [`DirectoryPicker`] and immediately begins loading `initial_path`.
    #[must_use]
    pub fn with_path(loader: Loader, initial_path: impl Into<String>) -> Self {
        let picker = Self::new(loader);
        picker.load(Navigation::Visit, Some(initial_path.into()), None);
        picker
    }

    /// Starts the initial directory load when no page, error, or active request is present.
    pub fn start(&self) {
        if matches!(self.inner.signals.phase.get_untracked(), LoadPhase::Idle) {
            self.load(Navigation::Visit, None, None);
        }
    }

    /// Navigates to `path`, clearing any active filter or inline location editor.
    pub fn navigate(&self, path: impl Into<String>) {
        let target = path.into();
        self.inner.signals.editing_location.set(false);
        self.inner.signals.filter.set(String::new());
        self.clear_selection();
        self.load(Navigation::Visit, Some(target), None);
    }

    /// Navigates backward in directory visit history, if available.
    pub fn back(&self) {
        let target = self.inner.runtime.borrow().history.back.last().cloned();
        if let Some(path) = target {
            self.inner.signals.editing_location.set(false);
            self.inner.signals.filter.set(String::new());
            self.clear_selection();
            self.load(Navigation::Back, Some(path), None);
        }
    }

    /// Navigates forward in directory visit history, if available.
    pub fn forward(&self) {
        let target = self.inner.runtime.borrow().history.forward.last().cloned();
        if let Some(path) = target {
            self.inner.signals.editing_location.set(false);
            self.inner.signals.filter.set(String::new());
            self.clear_selection();
            self.load(Navigation::Forward, Some(path), None);
        }
    }

    /// Navigates to the current directory's parent, if one exists.
    pub fn parent(&self) {
        let parent = self
            .inner
            .signals
            .phase
            .with_untracked(|phase| phase.active_page().and_then(|p| p.parent.clone()));
        if let Some(path) = parent {
            self.navigate(path);
        }
    }

    /// Retries a failed request or reloads the current location.
    pub fn refresh(&self) {
        let target = self
            .inner
            .signals
            .phase
            .with_untracked(|phase| match phase {
                LoadPhase::Failed { request, kind, .. } => {
                    (*kind, request.path.clone(), request.cursor.clone())
                }
                LoadPhase::Loaded {
                    pagination: PaginationPhase::Failed { request, .. },
                    ..
                } => (
                    Navigation::More,
                    request.path.clone(),
                    request.cursor.clone(),
                ),
                LoadPhase::Loaded {
                    page,
                    pagination: PaginationPhase::Idle | PaginationPhase::LoadingMore { .. },
                } => (Navigation::Refresh, Some(page.location.path.clone()), None),
                LoadPhase::Loading { previous, .. } => (
                    Navigation::Refresh,
                    previous.as_ref().map(|p| p.location.path.clone()),
                    None,
                ),
                LoadPhase::Idle => (Navigation::Refresh, None, None),
            });
        self.load(target.0, target.1, target.2);
    }

    /// Fetches the next page of directory entries if a continuation cursor is present and no
    /// request or error is currently active.
    pub fn load_more(&self) {
        let next = self
            .inner
            .signals
            .phase
            .try_with_untracked(LoadPhase::next_page_request)
            .flatten();
        if let Some((path, cursor)) = next {
            self.load(Navigation::More, Some(path), Some(cursor));
        }
    }

    /// Cancels any active directory fetch, dropping the in-flight future cleanly and restoring
    /// the previously loaded page when available (or returning coherently to `Idle`).
    pub fn cancel_loading(&self) {
        let cancelled = {
            let mut rt = self.inner.runtime.borrow_mut();
            rt.active_generation = rt.active_generation.saturating_add(1);
            rt.in_flight.take()
        };
        if let Some(in_flight) = cancelled {
            in_flight.task.cancel();
        }
        let updated = self.inner.signals.phase.try_update(|phase| {
            let current = std::mem::take(phase);
            *phase = match current {
                LoadPhase::Idle => LoadPhase::Idle,
                LoadPhase::Loading {
                    previous: Some(page),
                    ..
                }
                | LoadPhase::Failed {
                    previous: Some(page),
                    ..
                } => LoadPhase::Loaded {
                    page,
                    pagination: PaginationPhase::Idle,
                },
                LoadPhase::Loading { previous: None, .. }
                | LoadPhase::Failed { previous: None, .. } => LoadPhase::Idle,
                LoadPhase::Loaded {
                    page,
                    pagination: PaginationPhase::LoadingMore { .. },
                } => LoadPhase::Loaded {
                    page,
                    pagination: PaginationPhase::Idle,
                },
                LoadPhase::Loaded {
                    page,
                    pagination:
                        pagination @ (PaginationPhase::Idle | PaginationPhase::Failed { .. }),
                } => LoadPhase::Loaded { page, pagination },
            };
        });
        if updated.is_none() {
            return;
        }
        let Some((has_parent, current_path)) =
            self.inner.signals.phase.try_with_untracked(|phase| {
                let active = phase.active_page();
                (
                    active.is_some_and(|p| p.parent.is_some()),
                    active.map(|p| p.location.path.clone()),
                )
            })
        else {
            return;
        };
        let _ = self.inner.signals.can_parent.try_set(has_parent);
        let _ = self.inner.signals.editing_location.try_set(false);
        let _ = self
            .inner
            .signals
            .address
            .try_set(current_path.unwrap_or_default());
        self.recompute_rows();
    }

    /// Toggles visibility of hidden (`dot`) directories and prefetches more pages if needed.
    pub fn toggle_hidden(&self) {
        self.inner.signals.show_hidden.update(|show| *show = !*show);
        self.clear_selection();
        self.recompute_rows();
        self.maybe_prefetch_more(true);
    }

    /// Updates the case-insensitive folder filter string and prefetches more pages if fewer than
    /// [`MIN_SCROLLABLE_ROWS`] match.
    pub fn set_filter(&self, query: impl Into<String>) {
        self.inner.signals.filter.set(query.into());
        self.clear_selection();
        self.recompute_rows();
        self.maybe_prefetch_more(true);
    }

    /// Opens the inline editable address bar initialized to the active location path.
    pub fn begin_edit_location(&self) {
        let current = self.current_path().unwrap_or_default();
        self.inner.signals.address.set(current);
        self.inner.signals.editing_location.set(true);
    }

    /// Closes the inline editable address bar without navigating.
    pub fn cancel_edit_location(&self) {
        self.inner.signals.editing_location.set(false);
        if let Some(current) = self.current_path() {
            self.inner.signals.address.set(current);
        }
    }

    /// Updates the editable address string buffer.
    pub fn set_address(&self, address: impl Into<String>) {
        self.inner.signals.address.set(address.into());
    }

    /// Submits `address` and navigates to the trimmed path when non-empty.
    pub fn apply_address(&self, address: impl Into<String>) {
        let trimmed = address.into().trim().to_owned();
        if !trimmed.is_empty() {
            self.navigate(trimmed);
        } else {
            self.cancel_edit_location();
        }
    }

    /// Selects row `index` from the currently visible filtered listing.
    pub fn select_row(&self, index: usize) {
        let path = self
            .inner
            .signals
            .rows
            .with_untracked(|rows| rows.get(index).map(|entry| entry.location.path.clone()));
        if let Some(path) = path {
            self.inner.signals.selected_index.set(Some(index));
            self.inner.signals.selected_path.set(Some(path));
        }
    }

    /// Clears any explicit child directory selection.
    pub fn clear_selection(&self) {
        self.inner.signals.selected_index.set(None);
        self.inner.signals.selected_path.set(None);
    }

    /// Moves selection up or down within the filtered visible rows.
    pub fn move_selection(&self, delta: isize) {
        let len = self.inner.signals.rows.with_untracked(DirectoryRows::len);
        if len == 0 {
            return;
        }
        let next = match self.inner.signals.selected_index.get_untracked() {
            Some(current) => {
                if delta >= 0 {
                    current.saturating_add(delta.unsigned_abs()).min(len - 1)
                } else {
                    current.saturating_sub(delta.unsigned_abs())
                }
            }
            None if delta >= 0 => 0,
            None => len - 1,
        };
        self.select_row(next);
    }

    /// Selects the first visible directory row, if any.
    pub fn select_first(&self) {
        self.select_row(0);
    }

    /// Selects the last visible directory row, if any.
    pub fn select_last(&self) {
        let len = self.inner.signals.rows.with_untracked(DirectoryRows::len);
        if len > 0 {
            self.select_row(len - 1);
        }
    }

    /// Navigates into the currently selected directory row, if one is selected.
    pub fn open_selected(&self) {
        if let Some(path) = self.inner.signals.selected_path.get_untracked() {
            self.navigate(path);
        }
    }

    /// Path of the currently loaded location, if any.
    #[must_use]
    pub fn current_path(&self) -> Option<String> {
        self.inner
            .signals
            .phase
            .try_with_untracked(|phase| phase.active_page().map(|p| p.location.path.clone()))
            .flatten()
    }

    /// Selected child directory path if a row is highlighted, otherwise the currently open
    /// directory path. Pending navigation, failed reads, and unsubmitted location edits return
    /// `None`.
    #[must_use]
    pub fn selected_path(&self) -> Option<String> {
        self.selected_location().map(|loc| loc.path)
    }

    /// Selected child [`Location`] if a row is highlighted, otherwise the currently open page's
    /// [`Location`]. Pending navigation, failed reads, and unsubmitted location edits return
    /// `None`.
    #[must_use]
    pub fn selected_location(&self) -> Option<Location> {
        if self.inner.signals.editing_location.get_untracked()
            || !self
                .inner
                .signals
                .phase
                .with_untracked(LoadPhase::can_accept)
        {
            return None;
        }
        if let Some(selected) = self.inner.signals.selected_path.get_untracked()
            && let Some(loc) = self.inner.signals.rows.with_untracked(|rows| {
                rows.entries
                    .iter()
                    .find(|entry| entry.location.path == selected)
                    .map(|entry| entry.location.clone())
            })
        {
            return Some(loc);
        }
        self.inner
            .signals
            .phase
            .with_untracked(|phase| phase.active_page().map(|p| p.location.clone()))
    }

    /// Reactive signal indicating whether the current choice can be accepted (`selected_path().is_some()`).
    #[must_use]
    pub fn can_accept(&self) -> Signal<bool, LocalStorage> {
        let sigs = self.inner.signals;
        Signal::derive_local(move || {
            !sigs.editing_location.get() && sigs.phase.with(LoadPhase::can_accept)
        })
    }

    /// Reactive signal carrying the currently chosen path (selected child or loaded page path)
    /// displayed in [`crate::ui::picker::PickerStatus`].
    #[must_use]
    pub fn chosen_path(&self) -> Signal<String, LocalStorage> {
        let sigs = self.inner.signals;
        Signal::derive_local(move || {
            if let Some(selected) = sigs.selected_path.get()
                && sigs.rows.with(|rows| {
                    rows.entries
                        .iter()
                        .any(|entry| entry.location.path == selected)
                })
            {
                return selected;
            }
            sigs.phase
                .with(|phase| phase.active_page().map(|p| p.location.path.clone()))
                .unwrap_or_default()
        })
    }

    fn phase(&self) -> Signal<LoadPhase, LocalStorage> {
        self.inner.signals.phase.into()
    }

    /// Signal carrying the active in-flight navigation [`Request`], if any.
    #[must_use]
    pub fn pending_request(&self) -> Signal<Option<Request>, LocalStorage> {
        let phase = self.inner.signals.phase;
        Signal::derive_local(move || phase.with(LoadPhase::pending_request))
    }

    /// Signal carrying the active directory [`Page`].
    #[must_use]
    pub fn page(&self) -> Signal<Option<Page>, LocalStorage> {
        let phase = self.inner.signals.phase;
        Signal::derive_local(move || phase.with(|p| p.active_page().cloned()))
    }

    /// Signal carrying the filtered visible rows.
    #[must_use]
    pub fn rows(&self) -> Signal<DirectoryRows, LocalStorage> {
        self.inner.signals.rows.into()
    }

    /// Signal carrying the currently selected row index.
    #[must_use]
    pub fn selected_index(&self) -> Signal<Option<usize>, LocalStorage> {
        self.inner.signals.selected_index.into()
    }

    /// Signal indicating whether an initial/navigation directory load is in progress.
    #[must_use]
    pub fn is_loading(&self) -> Signal<bool, LocalStorage> {
        let phase = self.inner.signals.phase;
        Signal::derive_local(move || phase.with(LoadPhase::is_loading))
    }

    /// Signal indicating whether pagination append (`load_more`) is currently running.
    #[must_use]
    pub fn is_loading_more(&self) -> Signal<bool, LocalStorage> {
        let phase = self.inner.signals.phase;
        Signal::derive_local(move || phase.with(LoadPhase::is_loading_more))
    }

    /// Signal carrying the latest load error message, if any.
    #[must_use]
    pub fn error(&self) -> Signal<Option<String>, LocalStorage> {
        let phase = self.inner.signals.phase;
        Signal::derive_local(move || phase.with(LoadPhase::error))
    }

    /// Signal indicating whether hidden (`dot`) folders are currently shown.
    #[must_use]
    pub fn show_hidden(&self) -> Signal<bool, LocalStorage> {
        self.inner.signals.show_hidden.into()
    }

    /// Signal carrying the active folder filter query string.
    #[must_use]
    pub fn filter_query(&self) -> Signal<String, LocalStorage> {
        self.inner.signals.filter.into()
    }

    /// Signal indicating whether the inline address input is open.
    #[must_use]
    pub fn is_editing_location(&self) -> Signal<bool, LocalStorage> {
        self.inner.signals.editing_location.into()
    }

    /// Signal carrying the editable location bar string.
    #[must_use]
    pub fn address_text(&self) -> Signal<String, LocalStorage> {
        self.inner.signals.address.into()
    }

    /// Signal indicating whether backward navigation history is available.
    #[must_use]
    pub fn can_go_back(&self) -> Signal<bool, LocalStorage> {
        self.inner.signals.can_back.into()
    }

    /// Signal indicating whether forward navigation history is available.
    #[must_use]
    pub fn can_go_forward(&self) -> Signal<bool, LocalStorage> {
        self.inner.signals.can_forward.into()
    }

    /// Signal indicating whether the active directory has a parent directory.
    #[must_use]
    pub fn can_go_parent(&self) -> Signal<bool, LocalStorage> {
        self.inner.signals.can_parent.into()
    }

    fn load(&self, kind: Navigation, path: Option<String>, cursor: Option<String>) {
        let is_more = kind == Navigation::More;
        let request = Request { path, cursor };

        let previous_path = self.current_path();
        let mut can_start = true;
        let updated = self.inner.signals.phase.try_update(|phase| {
            let current = std::mem::take(phase);
            *phase = if is_more {
                match current {
                    LoadPhase::Loaded { page, .. } => LoadPhase::Loaded {
                        page,
                        pagination: PaginationPhase::LoadingMore {
                            request: request.clone(),
                        },
                    },
                    other => {
                        can_start = false;
                        other
                    }
                }
            } else {
                let previous = current.into_active_page();
                LoadPhase::Loading {
                    request: request.clone(),
                    previous,
                }
            };
        });
        if updated.is_none() || !can_start {
            return;
        }

        let loader = Rc::clone(&self.inner.loader);
        let (previous_task, load_gen) = {
            let mut rt = self.inner.runtime.borrow_mut();
            rt.active_generation = rt.active_generation.saturating_add(1);
            let load_gen = rt.active_generation;
            let prev = rt.in_flight.take();
            (prev, load_gen)
        };
        if let Some(prev) = previous_task {
            prev.task.cancel();
        }

        let future = loader(request.clone());
        let completed = Rc::new(Cell::new(false));
        let completed_task = Rc::clone(&completed);
        let weak_inner: Weak<DirectoryPickerInner> = Rc::downgrade(&self.inner);

        let task = spawn_local(async move {
            let result = future.await;
            completed_task.set(true);
            let Some(inner) = weak_inner.upgrade() else {
                return;
            };
            let is_current = {
                let mut guard = inner.runtime.borrow_mut();
                if guard.active_generation != load_gen {
                    false
                } else {
                    if guard
                        .in_flight
                        .as_ref()
                        .is_some_and(|active| active.generation == load_gen)
                    {
                        let cleared = guard.in_flight.take();
                        drop(cleared);
                    }
                    true
                }
            };
            if !is_current {
                return;
            }
            DirectoryPicker { inner }.finish_load(kind, previous_path, request, result);
        });

        let stale_task = {
            let mut rt = self.inner.runtime.borrow_mut();
            if !completed.get() && rt.active_generation == load_gen {
                rt.in_flight.replace(InFlight {
                    generation: load_gen,
                    task,
                })
            } else {
                Some(InFlight {
                    generation: load_gen,
                    task,
                })
            }
        };
        if let Some(stale) = stale_task {
            stale.task.cancel();
        }
    }

    fn finish_load(
        &self,
        kind: Navigation,
        previous_path: Option<String>,
        request: Request,
        result: Result<Page, String>,
    ) {
        if self
            .inner
            .signals
            .phase
            .try_with_untracked(|_| ())
            .is_none()
        {
            return;
        }
        let mut cursor_progressed = false;
        match result {
            Ok(loaded) => {
                if kind == Navigation::More {
                    let mut accepted = false;
                    let updated = self.inner.signals.phase.try_update(|phase| {
                        if let LoadPhase::Loaded { page, pagination } = phase
                            && page.location.path == loaded.location.path
                        {
                            accepted = true;
                            let mut seen: HashSet<String> = page
                                .entries
                                .iter()
                                .map(|entry| entry.location.path.clone())
                                .collect();
                            for entry in loaded.entries {
                                if seen.insert(entry.location.path.clone()) {
                                    page.entries.push(entry);
                                }
                            }
                            cursor_progressed = loaded.next_cursor != request.cursor;
                            page.next_cursor = loaded.next_cursor;
                            *pagination = PaginationPhase::Idle;
                        }
                    });
                    if updated.is_none() || !accepted {
                        return;
                    }
                } else {
                    let (can_back, can_forward) = {
                        let mut rt = self.inner.runtime.borrow_mut();
                        rt.history
                            .commit(kind, previous_path.as_deref(), &loaded.location.path);
                        (!rt.history.back.is_empty(), !rt.history.forward.is_empty())
                    };
                    cursor_progressed = loaded.next_cursor.is_some();
                    let _ = self.inner.signals.can_back.try_set(can_back);
                    let _ = self.inner.signals.can_forward.try_set(can_forward);
                    let _ = self
                        .inner
                        .signals
                        .can_parent
                        .try_set(loaded.parent.is_some());
                    let _ = self
                        .inner
                        .signals
                        .address
                        .try_set(loaded.location.path.clone());
                    let _ = self.inner.signals.editing_location.try_set(false);
                    if self
                        .inner
                        .signals
                        .phase
                        .try_set(LoadPhase::Loaded {
                            page: loaded,
                            pagination: PaginationPhase::Idle,
                        })
                        .is_some()
                    {
                        return;
                    }
                }
                self.recompute_rows();
                self.maybe_prefetch_more(cursor_progressed);
            }
            Err(message) => {
                let _ = self.inner.signals.phase.try_update(|phase| {
                    let current = std::mem::take(phase);
                    *phase = if kind == Navigation::More {
                        match current {
                            LoadPhase::Loaded { page, .. } => LoadPhase::Loaded {
                                page,
                                pagination: PaginationPhase::Failed {
                                    request,
                                    error: message,
                                },
                            },
                            other => other,
                        }
                    } else {
                        let previous = current.into_active_page();
                        LoadPhase::Failed {
                            request,
                            kind,
                            error: message,
                            previous,
                        }
                    };
                });
            }
        }
    }

    fn recompute_rows(&self) {
        let Some(show_hidden) = self.inner.signals.show_hidden.try_get_untracked() else {
            return;
        };
        let Some(query) = self.inner.signals.filter.try_get_untracked() else {
            return;
        };
        let Some(next_rows) = self.inner.signals.phase.try_with_untracked(|phase| {
            DirectoryRows::from_page(phase.active_page(), show_hidden, &query)
        }) else {
            return;
        };
        let selected_idx = self
            .inner
            .signals
            .selected_path
            .try_get_untracked()
            .flatten()
            .and_then(|path| next_rows.index_of_path(&path));
        if selected_idx.is_none() {
            let _ = self.inner.signals.selected_path.try_set(None);
        }
        let _ = self.inner.signals.selected_index.try_set(selected_idx);
        let _ = self.inner.signals.rows.try_set(next_rows);
    }

    fn maybe_prefetch_more(&self, cursor_progressed: bool) {
        if !cursor_progressed {
            return;
        }
        let Some(visible_count) = self
            .inner
            .signals
            .rows
            .try_with_untracked(DirectoryRows::len)
        else {
            return;
        };
        let has_more = self
            .inner
            .signals
            .phase
            .try_with_untracked(|phase| phase.next_page_request().is_some())
            .unwrap_or(false);
        if visible_count < MIN_SCROLLABLE_ROWS && has_more {
            self.load_more();
        }
    }
}
