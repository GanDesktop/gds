//! Lazy drag selection snapshots and in-window drag payload / drop outcome types.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use gds::ui::IconName;

use super::registry::TargetKind;
use crate::{
    entities::file::{
        directory::{Entry, EntryKind, LinkTarget},
        ui::FileIcon,
    },
    shared::lib::selection::Selection,
};

pub(in super::super) const PREVIEW_VISIBLE_ITEMS: usize = 3;

fn entry_is_directory(entry: &Entry) -> bool {
    entry.kind == EntryKind::Directory
        || matches!(
            entry.details.target,
            Some(LinkTarget::Resolved {
                kind: EntryKind::Directory,
                ..
            })
        )
}

#[derive(Clone, Debug)]
pub(in super::super) struct DragItem {
    pub(in super::super) path: PathBuf,
    pub(in super::super) name: String,
    pub(in super::super) icon: FileIcon,
    pub(in super::super) is_directory: bool,
}

impl From<&Entry> for DragItem {
    fn from(entry: &Entry) -> Self {
        Self {
            path: entry.path.clone(),
            name: entry.display_name.clone(),
            icon: FileIcon::for_entry(entry),
            is_directory: entry_is_directory(entry),
        }
    }
}

#[derive(Debug)]
struct DragSnapshotSource {
    rows: Arc<[Entry]>,
    selected: Selection<PathBuf>,
}

#[derive(Debug)]
struct DragSnapshotInner {
    source: std::sync::Mutex<Option<DragSnapshotSource>>,
    entries: OnceLock<Arc<[DragItem]>>,
}

impl DragSnapshotInner {
    fn entries(&self) -> &[DragItem] {
        self.entries
            .get_or_init(|| {
                let Some(source) = self
                    .source
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                else {
                    return Arc::from([]);
                };
                source
                    .rows
                    .iter()
                    .filter(|row| source.selected.contains(&row.path))
                    .map(DragItem::from)
                    .collect::<Vec<_>>()
                    .into()
            })
            .as_ref()
    }
}

#[derive(Clone, Debug)]
enum DragPayload {
    Single(Entry),
    Selection(Arc<DragSnapshotInner>),
}

/// Files carried by a drag that started in the file table.
#[derive(Clone, Debug)]
pub(in crate::pages::workspace) struct FileDrag {
    payload: DragPayload,
}

impl FileDrag {
    fn selection(inner: Arc<DragSnapshotInner>) -> Self {
        Self {
            payload: DragPayload::Selection(inner),
        }
    }

    fn single(entry: &Entry) -> Self {
        Self {
            payload: DragPayload::Single(entry.clone()),
        }
    }

    pub(in super::super) fn all_directories(&self) -> bool {
        match &self.payload {
            DragPayload::Single(entry) => entry_is_directory(entry),
            DragPayload::Selection(inner) => {
                let entries = inner.entries();
                !entries.is_empty() && entries.iter().all(|item| item.is_directory)
            }
        }
    }

    pub(in crate::pages::workspace) fn paths(&self) -> Vec<PathBuf> {
        match &self.payload {
            DragPayload::Single(entry) => vec![entry.path.clone()],
            DragPayload::Selection(inner) => inner
                .entries()
                .iter()
                .map(|item| item.path.clone())
                .collect(),
        }
    }

    pub(in crate::pages::workspace) fn count(&self) -> usize {
        match &self.payload {
            DragPayload::Single(_) => 1,
            DragPayload::Selection(inner) => inner.entries().len(),
        }
    }

    pub(in super::super) fn preview_items(&self) -> Vec<DragItem> {
        match &self.payload {
            DragPayload::Single(entry) => vec![DragItem::from(entry)],
            DragPayload::Selection(inner) => inner
                .entries()
                .iter()
                .take(PREVIEW_VISIBLE_ITEMS)
                .cloned()
                .collect(),
        }
    }
}

/// Frozen selection for drag payloads whose item slice materializes lazily on drag start.
#[derive(Clone, Default)]
pub(in super::super) struct DragSnapshot {
    inner: Option<Arc<DragSnapshotInner>>,
}

impl DragSnapshot {
    pub(in super::super) fn new(rows: &Arc<[Entry]>, selected: &Selection<PathBuf>) -> Self {
        if rows.is_empty() || selected.len() <= 1 {
            return Self { inner: None };
        }
        Self {
            inner: Some(Arc::new(DragSnapshotInner {
                source: std::sync::Mutex::new(Some(DragSnapshotSource {
                    rows: Arc::clone(rows),
                    selected: selected.clone(),
                })),
                entries: OnceLock::new(),
            })),
        }
    }

    #[cfg(test)]
    pub(in super::super) fn drag_for(
        &self,
        entry: &Entry,
        selected: &Selection<PathBuf>,
    ) -> FileDrag {
        self.drag_for_row(entry, selected.contains(&entry.path))
    }

    pub(in super::super) fn drag_for_row(&self, entry: &Entry, selected: bool) -> FileDrag {
        match (&self.inner, selected) {
            (Some(inner), true) => FileDrag::selection(Arc::clone(inner)),
            _ => FileDrag::single(entry),
        }
    }

    #[cfg(test)]
    pub(in super::super) fn is_materialized(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|inner| inner.entries.get().is_some())
    }
}

#[derive(Clone)]
pub(in super::super) struct TabDragPreview {
    pub(in super::super) id: u64,
    pub(in super::super) pinned: bool,
    pub(in super::super) selected: bool,
    pub(in super::super) icon: IconName,
    pub(in super::super) title: String,
    pub(in super::super) detail_path: String,
    pub(in super::super) grab_offset: (f32, f32),
}

#[derive(Clone)]
pub(in super::super) struct QuickAccessDragPreview {
    pub(in super::super) path: PathBuf,
    pub(in super::super) icon: IconName,
    pub(in super::super) label: String,
    pub(in super::super) selected: bool,
    pub(in super::super) grab_offset: (f32, f32),
}

#[derive(Clone)]
pub(in super::super) enum WindowDragPayload {
    Files(FileDrag),
    Tab(TabDragPreview),
    QuickAccess(QuickAccessDragPreview),
}

pub(in super::super) enum TabDropAction {
    Reorder { from_id: u64, to_id: u64 },
    AddQuickAccess { tab_id: u64 },
}

pub(in super::super) struct QuickAccessReorder {
    pub(in super::super) from: PathBuf,
    pub(in super::super) to: PathBuf,
}

pub(in super::super) struct FileDropOutcome {
    pub(in super::super) drag: FileDrag,
    pub(in super::super) kind: TargetKind,
    pub(in super::super) copy: bool,
}

#[derive(Clone)]
pub(super) enum ArmedDrag {
    File {
        entry: Entry,
        tab_id: u64,
        start: (f32, f32),
    },
    Tab {
        id: u64,
        pinned: bool,
        start: (f32, f32),
        grab_offset: (f32, f32),
    },
    QuickAccess {
        path: PathBuf,
        icon: IconName,
        label: String,
        start: (f32, f32),
        grab_offset: (f32, f32),
    },
}
