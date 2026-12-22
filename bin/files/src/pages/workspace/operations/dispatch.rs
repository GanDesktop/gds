//! Cross-domain operation dispatchers (open, rename, delete, paste, and column sort).

use std::path::{Path, PathBuf};

use gds::service::desktop::OpenMode;
use zgui::reactive::spawn_local;

use super::super::{
    navigation::{EnrichmentRunner, Navigator},
    projection::Rows,
    state::{
        context::Context,
        model::{Contents, Row, RowKey, TRASH_TASK_KEY, remote_task_key},
    },
};
use super::{
    archive_preview::{ArchivePreviewOps, is_candidate_archive_name},
    devices::DeviceOps,
    lifecycle::Lifecycle,
    local::LocalOps,
    paste::PasteOps,
    picker::PickerOps,
    remote::RemoteOps,
    tags::TagOps,
};
use crate::{
    entities::{
        file::columns::Column,
        location::{Location, scheme},
    },
    features::pick_files,
    shared::lib::clipboard::Payload,
};

pub(in crate::pages::workspace) struct Dispatch<'a>(pub &'a Context);

impl Dispatch<'_> {
    pub(in crate::pages::workspace) fn open_selected(&self) {
        let in_picker = self.0.read_untracked(|state| state.picker.is_some());
        let selected = self.0.read_untracked(|state| state.tab().selected());
        if selected.is_empty() {
            if in_picker {
                PickerOps(self.0).accept_picker();
            }
            return;
        }
        if selected.len() == 1 {
            let row = selected.into_iter().next().expect("single selected row");
            if in_picker
                && let Row::File(entry) = &row
                && !pick_files::Projection::is_directory(entry)
            {
                PickerOps(self.0).accept_picker();
                return;
            }
            self.open_row_value(row, false);
            return;
        }
        if in_picker {
            PickerOps(self.0).accept_picker();
            return;
        }
        let rows = Rows(self.0);
        let navigator = Navigator(self.0);
        let lifecycle = Lifecycle(self.0);
        for row in selected {
            match row {
                Row::File(entry) if pick_files::Projection::is_directory(&entry) => {
                    let location = rows.local_location(&entry.path);
                    navigator.new_tab(Some(location));
                }
                Row::File(entry) if entry.is_desktop_file() => {
                    lifecycle.open_desktop_entry(entry.path.clone(), false);
                }
                Row::File(entry) if is_candidate_archive_name(&entry.path) => {
                    ArchivePreviewOps(self.0).open_local_maybe_archive(entry, true);
                }
                Row::File(entry) => {
                    lifecycle.open_file(entry.path.clone(), OpenMode::DefaultApplication);
                }
                other => self.open_row_value(other, true),
            }
        }
    }

    pub(in crate::pages::workspace) fn open_row(&self, index: usize, new_tab: bool) {
        let row = self
            .0
            .read_untracked(|state| state.tab().rows.get(index).cloned());
        if let Some(row) = row {
            self.open_row_value(row, new_tab);
        }
    }

    fn open_row_value(&self, row: Row, new_tab: bool) {
        let in_picker = self.0.read_untracked(|state| state.picker.is_some());
        let navigator = Navigator(self.0);
        match row {
            Row::File(entry) => {
                if pick_files::Projection::is_directory(&entry) {
                    let location = Rows(self.0).local_location(&entry.path);
                    if new_tab && !in_picker {
                        navigator.new_tab(Some(location));
                    } else {
                        navigator.open(location);
                    }
                } else if in_picker {
                    PickerOps(self.0).activate_picker_path(entry.path.clone());
                } else if entry.is_desktop_file() {
                    Lifecycle(self.0).open_desktop_entry(entry.path.clone(), new_tab);
                } else if is_candidate_archive_name(&entry.path) {
                    ArchivePreviewOps(self.0).open_local_maybe_archive(entry, new_tab);
                } else {
                    Lifecycle(self.0).open_file(entry.path.clone(), OpenMode::DefaultApplication);
                }
            }
            Row::Place(location) => {
                if new_tab && !in_picker {
                    navigator.new_tab(Some(location));
                } else {
                    navigator.open(location);
                }
            }
            Row::Tag(tag) => {
                if let Ok(address) = scheme::TagAddress::new(&tag) {
                    let location = Location::Tags(address);
                    if new_tab && !in_picker {
                        navigator.new_tab(Some(location));
                    } else {
                        navigator.open(location);
                    }
                }
            }
            Row::Remote(entry) => RemoteOps(self.0).activate_remote(entry, new_tab),
            Row::Archive(row) => ArchivePreviewOps(self.0).activate_archive_row(row, new_tab),
            Row::Volume(volume) => DeviceOps(self.0).open_volume(&volume.id, new_tab),
            Row::Trash(_) => {}
        }
    }

    pub(in crate::pages::workspace) fn rename(&self) {
        if self.0.is_files_task_busy_untracked() {
            return;
        }
        let target = self.0.read_untracked(|state| {
            let selected = state.tab().selected();
            if selected.len() != 1 {
                return None;
            }
            selected.into_iter().next()
        });
        let Some(row) = target else {
            return;
        };
        match row {
            Row::Remote(entry) => RemoteOps(self.0).rename_remote(entry),
            Row::Volume(volume) => DeviceOps(self.0).rename_volume(volume),
            Row::File(entry) => LocalOps(self.0).rename_local(entry),
            Row::Place(_) | Row::Trash(_) | Row::Tag(_) | Row::Archive(_) => {}
        }
    }

    pub(in crate::pages::workspace) fn delete(&self, permanent: bool) {
        enum DeleteTarget {
            None,
            Favorites(Vec<Location>),
            Remote(Vec<Row>),
            Trash(bool),
            Tags(Vec<Row>),
            Local(Vec<PathBuf>),
        }
        let target = self.0.read_untracked(|state| {
            let tab = state.tab();
            let selected = tab.selected();
            if selected.is_empty() {
                return DeleteTarget::None;
            }
            if matches!(tab.navigation.location(), Location::Favorites) {
                if permanent {
                    return DeleteTarget::None;
                }
                let bookmarks: Vec<Location> = selected
                    .into_iter()
                    .filter_map(|row| match row {
                        Row::Place(loc) => Some(loc),
                        _ => None,
                    })
                    .collect();
                return if bookmarks.is_empty() {
                    DeleteTarget::None
                } else {
                    DeleteTarget::Favorites(bookmarks)
                };
            }
            if matches!(tab.contents, Contents::Trash(_)) {
                return if self.0.is_background_task_busy_untracked(TRASH_TASK_KEY) {
                    DeleteTarget::None
                } else {
                    DeleteTarget::Trash(false)
                };
            }
            if self.0.is_files_task_busy_untracked() {
                return DeleteTarget::None;
            }
            match tab.contents {
                Contents::Remote { .. } => DeleteTarget::Remote(selected),
                Contents::Tags { .. } if selected.iter().any(|r| matches!(r, Row::Tag(_))) => {
                    DeleteTarget::Tags(selected)
                }
                Contents::Directory | Contents::Recent(_) | Contents::Tags { .. } => {
                    let paths = selected
                        .into_iter()
                        .filter_map(|row| row.live_local_path().map(Path::to_path_buf))
                        .collect();
                    DeleteTarget::Local(paths)
                }
                _ => DeleteTarget::None,
            }
        });
        match target {
            DeleteTarget::None => {}
            DeleteTarget::Favorites(bookmarks) => {
                self.0.update(|state| {
                    for loc in &bookmarks {
                        state.places.set_favorite(loc.clone(), false);
                    }
                    let view = state.tab_mut().navigation.view_mut();
                    for loc in bookmarks {
                        view.selection.remove(&RowKey::Place(loc));
                    }
                });
                self.0.save_places();
                Navigator(self.0).refresh_location(&Location::Favorites);
                self.0.focus_content();
            }
            DeleteTarget::Remote(rows) => RemoteOps(self.0).delete_remote(rows),
            DeleteTarget::Trash(all) => LocalOps(self.0).restore_trash(true, all),
            DeleteTarget::Tags(rows) => TagOps(self.0).delete_tags(rows),
            DeleteTarget::Local(paths) => LocalOps(self.0).delete_local(paths, permanent),
        }
    }

    pub(in crate::pages::workspace) fn paste(&self) {
        enum PasteDestination {
            Local(PathBuf),
            Remote {
                tab_id: u64,
                address: gds::service::remote::Address,
                session: gds::service::remote::Session,
            },
        }
        if self.0.is_files_task_busy_untracked() {
            return;
        }
        let destination = self.0.read_untracked(|state| {
            let tab = state.tab();
            match &tab.contents {
                Contents::Directory => tab
                    .navigation
                    .path()
                    .map(|path| PasteDestination::Local(path.to_path_buf())),
                Contents::Remote { listing, session } => Some(PasteDestination::Remote {
                    tab_id: tab.id,
                    address: listing.address.clone(),
                    session: session.clone(),
                }),
                _ => None,
            }
        });
        let Some(destination) = destination else {
            return;
        };
        if let PasteDestination::Remote { tab_id, .. } = &destination
            && self
                .0
                .is_background_task_busy_untracked(&remote_task_key(*tab_id))
        {
            self.0
                .report_notice(crate::shared::i18n::text_untracked("remote-task-running"));
            return;
        }
        let clipboard = self.0.services().clipboard.clone();
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let payload = clipboard.read_payload().await;
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                match (destination, payload) {
                    (_, Ok(Payload::Empty)) => {}
                    (PasteDestination::Local(dest), Ok(Payload::Uris(uri_snap))) => {
                        RemoteOps(&ctx).paste_uri_payload_to_local(uri_snap, dest);
                    }
                    (PasteDestination::Local(dest), Ok(Payload::Local(snapshot))) => {
                        PasteOps(&ctx).start_local_paste(dest, snapshot);
                    }
                    (
                        PasteDestination::Remote {
                            tab_id,
                            address,
                            session,
                        },
                        Ok(Payload::Local(snapshot)),
                    ) => {
                        RemoteOps(&ctx)
                            .paste_local_payload_to_remote(snapshot, tab_id, address, session);
                    }
                    (
                        PasteDestination::Remote {
                            tab_id,
                            address,
                            session,
                        },
                        Ok(Payload::Uris(uri_snap)),
                    ) => {
                        RemoteOps(&ctx)
                            .paste_uri_payload_to_remote(uri_snap, tab_id, address, session);
                    }
                    (_, Err(error)) => ctx.report_notice(error.to_string()),
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn column_sort(&self, column: Column) {
        let id = Rows(self.0).sort_by(column);
        EnrichmentRunner(self.0).enrich_directory(id);
    }
}
