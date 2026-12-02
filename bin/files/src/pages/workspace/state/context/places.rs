//! Persistent places synchronization and preferences accessors on [`Context`].

use std::collections::HashMap;

use zgui::prelude::*;

use super::Context;
use crate::entities::{
    file::columns::Column,
    location::{Location, places::Places},
    preferences,
};

impl Context {
    /// Subscribe this window to external place-store updates (such as live
    /// `user-dirs.dirs` reloads) and rebase them onto any pending local edits.
    pub(in crate::pages::workspace) fn bind_places_sync(&self) {
        let Some(mut updates) =
            self.read_untracked(|state| state.places.subscribe_external_updates())
        else {
            return;
        };
        let weak = self.downgrade();
        let cancel = self.0.services.tasks.token();
        self.0.services.owner.with(|| {
            drop(spawn_local(async move {
                enum Event {
                    Cancelled,
                    Updated,
                    Closed,
                }
                loop {
                    let event = tokio::select! {
                        () = cancel.cancelled() => Event::Cancelled,
                        result = updates.changed() => match result {
                            Ok(()) => Event::Updated,
                            Err(_) => Event::Closed,
                        },
                    };
                    match event {
                        Event::Cancelled | Event::Closed => break,
                        Event::Updated => {
                            let snapshot = updates.borrow_and_update().clone();
                            let Some(snapshot) = snapshot else {
                                continue;
                            };
                            let Some(ctx) = weak.upgrade() else {
                                break;
                            };
                            ctx.update(|state| {
                                state.places.accept(snapshot);
                            });
                        }
                    }
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn save_places(&self) {
        let save = {
            let mut state = self.0.state.borrow_mut();
            if state.saving_places {
                return;
            }
            let Some(save) = state.places.take_save() else {
                return;
            };
            state.saving_places = true;
            save
        };
        self.work(
            "Save Files places",
            async move { save.run().await.map_err(|error| error.to_string()) },
            |ctx, result| {
                ctx.update(|state| {
                    state.saving_places = false;
                    if let Ok(snapshot) = result.as_ref() {
                        state.places.accept(snapshot.clone());
                    }
                });
                match result {
                    Ok(_) => ctx.save_places(),
                    Err(error) => ctx.report_notice(error),
                }
            },
        );
    }

    pub(in crate::pages::workspace) fn edit_preferences(
        &self,
        edit: impl FnOnce(&mut preferences::Preferences),
    ) {
        if let Err(error) = self.0.services.preferences.edit(edit) {
            self.report_notice(error.to_string());
        }
    }

    pub(in crate::pages::workspace) fn column_widths_map(
        places: &Places,
        location: &Location,
    ) -> HashMap<Column, f32> {
        places
            .column_widths(location.clone())
            .into_iter()
            .filter_map(|(id, width)| Column::from_id(&id).map(|column| (column, width)))
            .collect()
    }

    pub(in crate::pages::workspace) fn tags_enabled(&self) -> bool {
        self.0
            .services
            .preferences
            .state()
            .with(|prefs| prefs.tags.enabled)
    }

    pub(in crate::pages::workspace) fn tags_enabled_untracked(&self) -> bool {
        self.0.services.preferences.snapshot().tags.enabled
    }
}
