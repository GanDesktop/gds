use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use gds::service::{archive, remote, task_manager::Owner as TaskOwner};

static NEXT_WATCH_GENERATION: AtomicU64 = AtomicU64::new(1);
static NEXT_PLACE_INSPECTION_GENERATION: AtomicU64 = AtomicU64::new(1);

pub(in crate::pages::workspace) use super::search::{
    SearchSession, SearchStatus, SearchTreeRowMeta,
};
pub(in crate::pages::workspace) use super::tasks_and_prompts::*;

use crate::{
    entities::{
        file::{ViewMode, columns, directory, sorting},
        location::{
            Location,
            navigation::{HistoryView, Navigation},
            places::Places,
            volumes,
        },
    },
    features::{
        file_operations::{history, recycle},
        pick_files,
    },
    shared::lib::selection::{Selection, SelectionBacking},
};

#[cfg(test)]
thread_local! {
    static ROW_KEY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(in crate::pages::workspace) fn take_row_key_calls() -> usize {
    ROW_KEY_CALLS.with(|calls| calls.replace(0))
}

#[derive(Default)]
pub(in crate::pages::workspace) struct Visit {
    pub selection: Selection<RowKey>,
    pub anchor: Option<RowKey>,
    pub cursor: Option<RowKey>,
    pub scroll: f32,
    pub filter: String,
}

impl HistoryView for Visit {
    fn compact_for_history(&mut self) {
        self.selection.compact();
    }
}

#[derive(Clone, Debug)]
pub(in crate::pages::workspace) struct ArchiveRow {
    pub address: archive::ArchiveAddress,
    pub meta: archive::EntryMeta,
}

pub(in crate::pages::workspace) enum Contents {
    Unavailable(String),
    EmptyRemote,
    EmptyArchive,
    Directory,
    Recent(Vec<directory::Entry>),
    Places(Vec<Location>),
    Network {
        mounts: Vec<PathBuf>,
        error: Option<String>,
    },
    Trash(Vec<recycle::Entry>),
    Tags {
        listing: crate::entities::tags::Listing,
        backend: crate::entities::tags::Baloo,
        entries: Vec<directory::Entry>,
    },
    Remote {
        listing: remote::Listing,
        session: remote::Session,
    },
    Archive {
        address: archive::ArchiveAddress,
        index: Arc<archive::ArchiveIndex>,
        entries: Vec<ArchiveRow>,
    },
    Volumes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum AddressPresentation {
    Breadcrumbs,
    Editing { original: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::pages::workspace) enum RowKey {
    Local(PathBuf),
    Place(Location),
    Trash(std::ffi::OsString),
    Tag(String),
    Remote(remote::Address),
    Archive(archive::ArchiveAddress),
    Volume(volumes::VolumeId),
}

#[derive(Clone)]
pub(in crate::pages::workspace) enum Row {
    File(directory::Entry),
    Place(Location),
    Trash(recycle::Entry),
    Tag(String),
    Remote(remote::Entry),
    Archive(ArchiveRow),
    Volume(volumes::Volume),
}

impl Row {
    pub fn key(&self) -> RowKey {
        #[cfg(test)]
        ROW_KEY_CALLS.with(|calls| calls.set(calls.get() + 1));
        match self {
            Self::File(entry) => RowKey::Local(entry.path.clone()),
            Self::Place(location) => RowKey::Place(location.clone()),
            Self::Trash(entry) => RowKey::Trash(entry.id.clone()),
            Self::Tag(tag) => RowKey::Tag(tag.clone()),
            Self::Remote(entry) => RowKey::Remote(entry.address.clone()),
            Self::Archive(row) => RowKey::Archive(row.address.clone()),
            Self::Volume(volume) => RowKey::Volume(volume.id.clone()),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File(entry) => Some(&entry.path),
            Self::Trash(entry) => Some(&entry.original_path),
            _ => None,
        }
    }

    /// Returns the live local filesystem path for active file/folder rows only.
    ///
    /// Unlike [`Self::path`], this intentionally returns `None` for [`Self::Trash`], whose
    /// `original_path` may now belong to a newer live file at the former location.
    pub fn live_local_path(&self) -> Option<&Path> {
        match self {
            Self::File(entry) => Some(&entry.path),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::File(entry) => entry.label().to_owned(),
            Self::Place(location) => location.label(),
            Self::Trash(entry) => entry.name.to_string_lossy().into_owned(),
            Self::Tag(tag) => tag.rsplit('/').next().unwrap_or(tag).to_owned(),
            Self::Remote(entry) => entry.name.clone(),
            Self::Archive(row) => row.meta.name.clone(),
            Self::Volume(volume) => volume.name.clone(),
        }
    }

    pub fn matches_prefix(&self, lowercase_prefix: &str) -> bool {
        if lowercase_prefix.is_empty() {
            return false;
        }
        match self {
            Self::File(entry) => entry.matches_prefix(lowercase_prefix),
            Self::Place(location) => str_starts_with_lowercase(&location.label(), lowercase_prefix),
            Self::Trash(entry) => {
                str_starts_with_lowercase(&entry.name.to_string_lossy(), lowercase_prefix)
            }
            Self::Tag(tag) => {
                let leaf = tag.rsplit('/').next().unwrap_or(tag);
                str_starts_with_lowercase(leaf, lowercase_prefix)
            }
            Self::Remote(entry) => str_starts_with_lowercase(&entry.name, lowercase_prefix),
            Self::Archive(row) => str_starts_with_lowercase(&row.meta.name, lowercase_prefix),
            Self::Volume(volume) => str_starts_with_lowercase(&volume.name, lowercase_prefix),
        }
    }

    pub fn icon(&self) -> gds::ui::IconName {
        use gds::ui::IconName;
        match self {
            Self::File(entry) => {
                if entry.kind == directory::EntryKind::Directory {
                    IconName::Folder
                } else {
                    IconName::File
                }
            }
            Self::Place(location) => location.icon(),
            Self::Trash(entry) => match entry.kind {
                directory::EntryKind::Directory => IconName::Folder,
                directory::EntryKind::SymbolicLink => IconName::Link,
                directory::EntryKind::File => IconName::File,
                _ => IconName::FileQuestionMark,
            },
            Self::Tag(_) => IconName::Tag,
            Self::Remote(entry) => {
                if entry.kind == remote::EntryKind::Directory {
                    IconName::Folder
                } else {
                    IconName::File
                }
            }
            Self::Archive(row) => match row.meta.kind {
                archive::EntryKind::Directory => IconName::Folder,
                archive::EntryKind::SymbolicLink => IconName::Link,
                archive::EntryKind::Other => IconName::FileQuestionMark,
                archive::EntryKind::File => IconName::File,
            },
            Self::Volume(_) => IconName::HardDrive,
        }
    }
}

fn str_starts_with_lowercase(haystack: &str, lowercase_prefix: &str) -> bool {
    if haystack.is_ascii() {
        lowercase_prefix.is_ascii()
            && haystack
                .as_bytes()
                .get(..lowercase_prefix.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(lowercase_prefix.as_bytes()))
    } else {
        haystack.to_lowercase().starts_with(lowercase_prefix)
    }
}

#[derive(Clone, Copy)]
pub(in crate::pages::workspace) enum InitialVisit {
    Restored,
    Explicit,
}

pub(in crate::pages::workspace) struct ActiveLoad {
    request_id: u64,
    work: TaskOwner,
}

impl ActiveLoad {
    pub fn new(request_id: u64, work: TaskOwner) -> Self {
        Self { request_id, work }
    }

    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    pub fn cancel(self) {
        self.work.cancel();
    }
}

pub(in crate::pages::workspace) struct ActivePlaceInspection {
    generation: u64,
    work: TaskOwner,
}

impl ActivePlaceInspection {
    pub fn new(work: TaskOwner) -> Self {
        Self {
            generation: NEXT_PLACE_INSPECTION_GENERATION.fetch_add(1, Ordering::Relaxed),
            work,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancel(self) {
        self.work.cancel();
    }
}

pub(in crate::pages::workspace) enum TabWork {
    Loading(ActiveLoad),
    AwaitingConnect { request_id: u64 },
    AwaitingPassword { request_id: u64 },
    InspectingPlaces(ActivePlaceInspection),
}

impl TabWork {
    pub fn cancel(self) {
        match self {
            Self::Loading(load) => load.cancel(),
            Self::AwaitingConnect { .. } | Self::AwaitingPassword { .. } => {}
            Self::InspectingPlaces(inspection) => inspection.cancel(),
        }
    }
}

pub(in crate::pages::workspace) struct ActiveWatch {
    generation: u64,
    work: TaskOwner,
}

impl ActiveWatch {
    pub fn new(work: TaskOwner) -> Self {
        Self {
            generation: NEXT_WATCH_GENERATION.fetch_add(1, Ordering::Relaxed),
            work,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancel(self) {
        self.work.cancel();
    }
}

pub(in crate::pages::workspace) struct CachedSortOrder {
    pub revision: u64,
    pub loading: bool,
    pub entries_len: usize,
    pub sort: sorting::Sort,
    pub indices: Vec<usize>,
}

impl CachedSortOrder {
    pub fn matches(
        &self,
        revision: u64,
        loading: bool,
        entries_len: usize,
        sort: sorting::Sort,
    ) -> bool {
        self.revision == revision
            && self.loading == loading
            && self.entries_len == entries_len
            && self.sort == sort
    }
}

pub(in crate::pages::workspace) struct Tab {
    pub id: u64,
    pub navigation: Navigation<Visit>,
    pub contents: Contents,
    pub rows: Vec<Row>,
    pub backing: Arc<SelectionBacking<RowKey>>,
    pub mode: ViewMode,
    pub sort: sorting::Sort,
    pub sort_cache: Option<CachedSortOrder>,
    pub place_entries: HashMap<PathBuf, directory::Entry>,
    pub columns: columns::Layout,
    pub pinned: bool,
    pub initial: InitialVisit,
    pub work: Option<TabWork>,
    pub watch: Option<ActiveWatch>,
    pub enrichment: Option<super::enrichment::Enrichment>,
    pub search: Option<SearchSession>,
    pub reveal: Vec<PathBuf>,
    pub reveal_hidden: bool,
}

impl Tab {
    pub fn new(id: u64, location: Location, places: &Places, pinned: bool) -> Self {
        let path = location.local_path().map(Path::to_owned);
        let contents = match &location {
            Location::Directory(_) | Location::Volume { .. } | Location::Tags(_) => {
                Contents::Directory
            }
            Location::Recent => Contents::Recent(Vec::new()),
            Location::Favorites => Contents::Places(places.favorites.clone()),
            Location::Network => Contents::Network {
                mounts: Vec::new(),
                error: None,
            },
            Location::Trash => Contents::Trash(Vec::new()),
            Location::Volumes => Contents::Volumes,
            Location::Remote(_) => Contents::EmptyRemote,
            Location::Archive(_) => Contents::EmptyArchive,
        };
        Self {
            id,
            mode: places.effective_view_mode(location.clone()),
            sort: places.effective_sort(location.clone()),
            sort_cache: None,
            place_entries: HashMap::new(),
            columns: places.effective_columns(location.clone()).clone(),
            navigation: Navigation::new(location, path),
            contents,
            rows: Vec::new(),
            backing: SelectionBacking::from_items(std::iter::empty()),
            pinned,
            initial: InitialVisit::Explicit,
            work: None,
            watch: None,
            enrichment: None,
            search: None,
            reveal: Vec::new(),
            reveal_hidden: false,
        }
    }

    pub fn restored(mut self) -> Self {
        self.initial = InitialVisit::Restored;
        self
    }

    pub fn set_load_work(&mut self, request_id: u64, work: TaskOwner) {
        self.cancel_work();
        self.work = Some(TabWork::Loading(ActiveLoad::new(request_id, work)));
    }

    pub fn set_awaiting_connect(&mut self, request_id: u64) {
        self.cancel_work();
        self.work = Some(TabWork::AwaitingConnect { request_id });
    }

    pub fn set_awaiting_password(&mut self, request_id: u64) {
        self.cancel_work();
        self.work = Some(TabWork::AwaitingPassword { request_id });
    }

    pub fn set_place_inspection(&mut self, work: TaskOwner) -> u64 {
        self.cancel_work();
        let inspection = ActivePlaceInspection::new(work);
        let generation = inspection.generation();
        self.work = Some(TabWork::InspectingPlaces(inspection));
        generation
    }

    pub fn clear_load_work(&mut self, request_id: u64) {
        let matches = match self.work.as_ref() {
            Some(TabWork::Loading(active)) => active.request_id() == request_id,
            Some(
                TabWork::AwaitingConnect { request_id: active }
                | TabWork::AwaitingPassword { request_id: active },
            ) => *active == request_id,
            Some(TabWork::InspectingPlaces(_)) | None => false,
        };
        if matches {
            self.cancel_work();
        }
    }

    pub fn is_place_inspection_current(&self, generation: u64) -> bool {
        matches!(
            self.work.as_ref(),
            Some(TabWork::InspectingPlaces(active)) if active.generation() == generation
        )
    }

    pub fn clear_place_inspection(&mut self, generation: u64) {
        if self.is_place_inspection_current(generation) {
            self.cancel_work();
        }
    }

    pub fn awaiting_connect_request(&self) -> Option<u64> {
        match self.work.as_ref() {
            Some(TabWork::AwaitingConnect { request_id }) => Some(*request_id),
            _ => None,
        }
    }

    pub fn has_active_load(&self) -> bool {
        matches!(
            self.work.as_ref(),
            Some(
                TabWork::Loading(_)
                    | TabWork::AwaitingConnect { .. }
                    | TabWork::AwaitingPassword { .. }
            )
        )
    }

    pub fn cancel_work(&mut self) {
        if let Some(work) = self.work.take() {
            work.cancel();
        }
    }

    pub fn set_watch(&mut self, work: TaskOwner) -> u64 {
        self.clear_watch();
        let watch = ActiveWatch::new(work);
        let generation = watch.generation();
        self.watch = Some(watch);
        generation
    }

    pub fn clear_watch(&mut self) {
        if let Some(watch) = self.watch.take() {
            watch.cancel();
        }
    }

    pub fn is_watch_current(&self, generation: u64) -> bool {
        self.watch
            .as_ref()
            .is_some_and(|watch| watch.generation() == generation)
    }

    pub fn cancel(&mut self) {
        self.enrichment = None;
        self.search = None;
        self.clear_watch();
        self.cancel_work();
    }

    pub(in crate::pages::workspace) fn active_search(&self) -> Option<&SearchSession> {
        self.search.as_ref().filter(|session| session.is_active())
    }

    pub(in crate::pages::workspace) fn active_search_mut(&mut self) -> Option<&mut SearchSession> {
        self.search.as_mut().filter(|session| session.is_active())
    }

    pub(in crate::pages::workspace) fn is_recursive_search_active(&self) -> bool {
        self.active_search().is_some()
    }

    pub(in crate::pages::workspace) fn is_search_tree_active(&self) -> bool {
        self.active_search()
            .is_some_and(SearchSession::has_active_query)
    }

    pub fn key_at(&self, index: usize) -> Option<RowKey> {
        if self.backing.len() == self.rows.len() {
            self.backing.items().get(index).cloned()
        } else {
            self.rows.get(index).map(Row::key)
        }
    }

    /// Visit currently selected rows in projected display order without scanning `self.rows`
    /// when `self.backing` is synchronized 1-to-1 with `self.rows`.
    pub fn visit_selected(&self, mut visit: impl FnMut(&Row)) {
        let selection = &self.navigation.view().selection;
        if selection.is_empty() || self.rows.is_empty() {
            return;
        }
        if self.backing.len() == self.rows.len() {
            if let Some(range) = selection.range_on(&self.backing) {
                if let Some(slice) = self.rows.get(*range.start()..=*range.end()) {
                    for row in slice {
                        visit(row);
                    }
                }
                return;
            }
            if let [only] = selection.as_slice() {
                if let Some(row) = self
                    .backing
                    .position(only)
                    .and_then(|index| self.rows.get(index))
                {
                    visit(row);
                }
                return;
            }
            let mut indices: Vec<usize> = selection
                .iter()
                .filter_map(|key| self.backing.position(key))
                .collect();
            indices.sort_unstable();
            for index in indices {
                if let Some(row) = self.rows.get(index) {
                    visit(row);
                }
            }
            return;
        }
        for row in &self.rows {
            if selection.contains(&row.key()) {
                visit(row);
            }
        }
    }

    pub fn selected(&self) -> Vec<Row> {
        let selection_len = self.navigation.view().selection.len();
        if selection_len == 0 || self.rows.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(selection_len.min(self.rows.len()));
        self.visit_selected(|row| out.push(row.clone()));
        out
    }

    pub fn is_pure_tag_catalogue(&self) -> bool {
        matches!(self.contents, Contents::Tags { .. })
            && !self.rows.iter().any(|row| matches!(row, Row::File(_)))
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::pages::workspace) enum Pane {
    Files,
    Settings,
    Help,
}

#[derive(Clone, Default)]
pub(in crate::pages::workspace) struct Pages {
    stack: Vec<Pane>,
}

impl Pages {
    pub fn current(&self) -> Pane {
        self.stack.last().copied().unwrap_or(Pane::Files)
    }

    pub fn open(&mut self, page: Pane) {
        if page == Pane::Files {
            self.stack.clear();
        } else if let Some(index) = self.stack.iter().position(|current| *current == page) {
            self.stack.truncate(index + 1);
        } else {
            self.stack.push(page);
        }
    }

    pub fn back(&mut self) {
        self.stack.pop();
    }
}

/// Non-empty ordered tab strip enforcing `active < tabs.len()` by construction.
pub(in crate::pages::workspace) struct TabStrip {
    tabs: Vec<Tab>,
    active: usize,
}

impl TabStrip {
    pub fn new(tabs: Vec<Tab>, active: usize) -> Self {
        assert!(!tabs.is_empty(), "TabStrip requires at least one tab");
        assert!(
            active < tabs.len(),
            "TabStrip active index {active} out of bounds for {} tabs",
            tabs.len()
        );
        Self { tabs, active }
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn active_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Tab> {
        self.tabs.iter_mut()
    }

    pub fn by_id(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn by_id_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn position_by_id(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index < self.tabs.len() && self.active != index {
            self.active = index;
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub fn push(&mut self, tab: Tab) {
        self.tabs.push(tab);
    }

    pub fn insert_and_activate(&mut self, index: usize, tab: Tab) {
        let index = index.min(self.tabs.len());
        self.tabs.insert(index, tab);
        self.active = index;
    }

    pub fn insert_batch_and_activate_last(&mut self, insert_at: usize, tabs: Vec<Tab>) {
        if tabs.is_empty() {
            return;
        }
        let insert_at = insert_at.min(self.tabs.len());
        let count = tabs.len();
        for (offset, tab) in tabs.into_iter().enumerate() {
            self.tabs.insert(insert_at + offset, tab);
        }
        self.active = insert_at + count - 1;
    }

    /// Removes the tab at `index`. When removing the last remaining tab, inserts the replacement
    /// produced by `fallback` so the strip stays non-empty and activates index `0`.
    pub fn remove_or_replace(
        &mut self,
        index: usize,
        fallback: impl FnOnce() -> Tab,
    ) -> (Tab, Option<u64>) {
        let removed = self.tabs.remove(index);
        let replacement_id = if self.tabs.is_empty() {
            let replacement = fallback();
            let id = replacement.id;
            self.tabs.push(replacement);
            self.active = 0;
            Some(id)
        } else {
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len() - 1;
            } else if index < self.active {
                self.active -= 1;
            }
            None
        };
        (removed, replacement_id)
    }

    pub fn toggle_pin(&mut self, index: usize) -> Option<(Location, bool)> {
        if index >= self.tabs.len() {
            return None;
        }
        let active_id = self.tabs[self.active].id;
        let now_pinned = !self.tabs[index].pinned;
        self.tabs[index].pinned = now_pinned;
        let loc = self.tabs[index].navigation.location().clone();
        let tab = self.tabs.remove(index);
        let dest = self.tabs.iter().filter(|item| item.pinned).count();
        self.tabs.insert(dest, tab);
        if let Some(next_active) = self.tabs.iter().position(|item| item.id == active_id) {
            self.active = next_active;
        }
        Some((loc, now_pinned))
    }

    pub fn reorder(&mut self, from: usize, to: usize) -> Option<bool> {
        let len = self.tabs.len();
        if from >= len || to >= len || from == to {
            return None;
        }
        let pinned = self.tabs[from].pinned;
        let pinned_count = self.tabs.iter().filter(|tab| tab.pinned).count();
        let target = if pinned {
            to.min(pinned_count.saturating_sub(1))
        } else {
            to.max(pinned_count).min(len - 1)
        };
        if from == target {
            return None;
        }
        let active_id = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(target, tab);
        if let Some(next_active) = self.tabs.iter().position(|item| item.id == active_id) {
            self.active = next_active;
        }
        Some(pinned)
    }
}

impl std::ops::Deref for TabStrip {
    type Target = [Tab];

    fn deref(&self) -> &Self::Target {
        &self.tabs
    }
}

impl<'a> IntoIterator for &'a TabStrip {
    type Item = &'a Tab;
    type IntoIter = std::slice::Iter<'a, Tab>;

    fn into_iter(self) -> Self::IntoIter {
        self.tabs.iter()
    }
}

impl<'a> IntoIterator for &'a mut TabStrip {
    type Item = &'a mut Tab;
    type IntoIter = std::slice::IterMut<'a, Tab>;

    fn into_iter(self) -> Self::IntoIter {
        self.tabs.iter_mut()
    }
}

pub(in crate::pages::workspace) struct State {
    pub tabs: TabStrip,
    pub next_tab: u64,
    pub home: PathBuf,
    pub places: Places,
    pub history: history::History,
    pub picker: Option<pick_files::Session>,
    pub saving_places: bool,
    pub pending_device_removals: Vec<volumes::DeviceAction>,
}

impl State {
    pub fn new(
        tabs: TabStrip,
        next_tab: u64,
        home: PathBuf,
        places: Places,
        picker: Option<pick_files::Session>,
    ) -> Self {
        Self {
            tabs,
            next_tab,
            home,
            places,
            history: Default::default(),
            picker,
            saving_places: false,
            pending_device_removals: Vec::new(),
        }
    }

    pub fn active_index(&self) -> usize {
        self.tabs.active_index()
    }

    pub fn tab(&self) -> &Tab {
        self.tabs.active()
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        self.tabs.active_mut()
    }

    pub fn tab_by_id(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.by_id_mut(id)
    }

    pub fn allows_multiple(&self) -> bool {
        matches!(
            self.tab().contents,
            Contents::Directory
                | Contents::Trash(_)
                | Contents::Remote { .. }
                | Contents::Archive { .. }
        ) && self
            .picker
            .as_ref()
            .is_none_or(|picker| picker.allows_multiple())
    }
}

#[cfg(test)]
mod tests;
