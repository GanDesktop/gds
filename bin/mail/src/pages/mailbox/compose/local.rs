//! Local draft revisions and the durable write queue shared with shutdown checkpoints.
use crate::{
    features::draft::{Entry, Fields, Store},
    pages::mailbox::tasks::WindowTasks,
};
use gds::{app::Gds, i18n::text_untracked as text};
use std::sync::Arc;
use uuid::Uuid;
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct DraftBook {
    pub(super) store: RwSignal<Option<Arc<Store>>, LocalStorage>,
    pub(super) entries: RwSignal<Vec<Entry>, LocalStorage>,
    pub(super) active: RwSignal<Uuid>,
    pub(super) revision: RwSignal<u64>,
    pub(super) error: RwSignal<Option<String>>,
}
impl DraftBook {
    pub(super) fn new() -> Self {
        Self {
            store: RwSignal::new_local(None),
            entries: RwSignal::new_local(Vec::new()),
            active: RwSignal::new(Uuid::new_v4()),
            revision: RwSignal::new(0),
            error: RwSignal::new(None),
        }
    }
    pub(super) fn save(self, id: Uuid, fields: Fields, window: WindowTasks) {
        self.revision.update(|r| *r += 1);
        let entry = Entry {
            id,
            revision: self.revision.get_untracked(),
            fields,
        };
        self.remember(&entry);
        self.persist(entry, window);
    }

    pub(super) fn disk_error(self, error: &anyhow::Error) {
        self.error.set(Some(format!(
            "{} · {error}",
            text("mail-draft-storage-error")
        )));
    }

    fn remember(self, entry: &Entry) {
        self.entries.update(|entries| {
            if let Some(index) = entries.iter().position(|e| e.id == entry.id) {
                if entry.fields.is_empty() {
                    entries.remove(index);
                } else {
                    entries[index] = entry.clone();
                }
            } else if !entry.fields.is_empty() {
                entries.insert(0, entry.clone());
            }
        });
    }

    fn persist(self, entry: Entry, window: WindowTasks) {
        let Some(store) = self.store.get_untracked() else {
            return;
        };
        if store.queue(entry) {
            let task = Gds::current()
                .tasks()
                .scope()
                .spawn_blocking_named("Save compose draft", move || store.drain());
            window.with_owner(|| {
                drop(zgui::task::spawn_local(async move {
                    match task
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result)
                    {
                        Ok(()) => self.error.set(None),
                        Err(error) => self.disk_error(&error),
                    }
                }));
            });
        }
    }
}
