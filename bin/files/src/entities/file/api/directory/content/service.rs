//! Files publishes the immutable MIME dataset and its derived caches as one generation.

use std::{
    cell::Cell,
    collections::HashMap,
    fmt,
    rc::Rc,
    sync::{Arc, RwLock},
};

use gds::{
    app::Gds,
    service::{
        desktop::mime::MimeDatabase,
        task_manager::{Error, Scope},
    },
};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, on_cleanup_local, spawn_local};

use super::descriptions::DescriptionStore;
use crate::shared::lib::ApplicationService;

struct Generation {
    database: Arc<MimeDatabase>,
    ancestors: RwLock<HashMap<Box<str>, Vec<Arc<str>>>>,
    descriptions: DescriptionStore,
}

#[derive(Clone)]
pub(crate) struct MimeGeneration(Arc<Generation>);

impl fmt::Debug for MimeGeneration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MimeGeneration")
            .field(&self.0.database.mime_dirs())
            .finish()
    }
}

impl MimeGeneration {
    pub(super) fn new(database: MimeDatabase) -> Self {
        Self(Arc::new(Generation {
            descriptions: DescriptionStore::new(database.mime_dirs().to_vec()),
            database: Arc::new(database),
            ancestors: Default::default(),
        }))
    }

    pub(super) fn database(&self) -> &MimeDatabase {
        &self.0.database
    }
    pub(crate) fn dataset(&self) -> Arc<MimeDatabase> {
        self.0.database.clone()
    }
    pub(crate) fn descriptions(&self) -> &DescriptionStore {
        &self.0.descriptions
    }
    pub(super) fn ancestors(&self) -> &RwLock<HashMap<Box<str>, Vec<Arc<str>>>> {
        &self.0.ancestors
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Capture on the UI thread before dispatching work.
    pub(crate) fn current() -> Self {
        MimeCatalog::current().snapshot()
    }

    #[cfg(test)]
    pub(crate) fn fixture_empty() -> Self {
        Self::new(MimeDatabase::from_base_directories(&[]))
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        if let Some(ui) =
            Gds::try_current().and_then(|app| app.with(ApplicationService::<Rc<MimeUi>>::get))
        {
            return ui.catalog.snapshot();
        }
        Self::new(MimeDatabase::from_xdg())
    }
}

#[derive(Clone)]
pub(crate) struct MimeCatalog(Arc<RwLock<Option<MimeGeneration>>>);

struct MimeUi {
    catalog: MimeCatalog,
    revision: RwSignal<u64, LocalStorage>,
    requested: Cell<u64>,
    loading: Cell<bool>,
}

impl MimeUi {
    fn current() -> Rc<Self> {
        Gds::current()
            .with(ApplicationService::<Rc<Self>>::get)
            .expect("install the Files MIME catalog before accessing its generation")
    }
}

impl MimeCatalog {
    pub(crate) fn new() -> Self {
        Self(Arc::new(RwLock::new(None)))
    }

    pub(crate) fn current() -> Self {
        MimeUi::current().catalog.clone()
    }

    pub(crate) fn snapshot(&self) -> MimeGeneration {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .expect("load the initial MIME database before mounting Files")
            .clone()
    }

    fn publish(&self, generation: MimeGeneration) {
        let previous = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(generation);
        drop(previous);
    }

    pub(crate) fn install(&self, app: &Gds) {
        app.with(|| {
            ApplicationService::install(Rc::new(MimeUi {
                catalog: self.clone(),
                revision: RwSignal::new_local(0),
                requested: Cell::new(0),
                loading: Cell::new(false),
            }))
        });
    }

    /// Installs an XDG MIME fixture on a standalone test `Gds` root that bypasses `FilesProcess`.
    #[cfg(test)]
    pub(crate) fn install_fixture(app: Gds) -> Gds {
        let catalog = Self::new();
        catalog.publish(MimeGeneration::new(MimeDatabase::from_xdg()));
        catalog.install(&app);
        app
    }

    async fn load(tasks: &Scope) -> Result<MimeGeneration, Error> {
        tasks
            .spawn_blocking_named("Read shared MIME database", || {
                MimeGeneration::new(MimeDatabase::from_xdg())
            })
            .await
    }

    pub(crate) async fn load_initial(&self, tasks: &Scope) -> Result<(), Error> {
        self.publish(Self::load(tasks).await?);
        Ok(())
    }

    pub(crate) fn revision() -> ReadSignal<u64, LocalStorage> {
        MimeUi::current().revision.read_only()
    }

    pub(crate) fn observe_reload(callback: impl Fn() + 'static) {
        let ui = MimeUi::current();
        let owner = Owner::current().expect("observe MIME reloads within a window");
        let effect = RenderEffect::new(move |previous: Option<u64>| {
            let revision = ui.revision.get();
            if previous.is_some_and(|previous| previous != revision) {
                owner.with(&callback);
            }
            revision
        });
        on_cleanup_local(move || drop(effect));
    }

    pub(crate) fn reload(app: &Gds) {
        let ui = MimeUi::current();
        ui.requested.set(ui.requested.get().wrapping_add(1));
        if ui.loading.replace(true) {
            return;
        }
        let tasks = app.tasks().scope();
        app.with(|| {
            drop(spawn_local(async move {
                loop {
                    let request = ui.requested.get();
                    match Self::load(&tasks).await {
                        Ok(_) if request != ui.requested.get() => continue,
                        Ok(generation) => {
                            ui.catalog.publish(generation);
                            ui.revision.try_set(request);
                        }
                        Err(err) => tracing::debug!(%err, "MIME reload stopped"),
                    }
                    ui.loading.set(false);
                    break;
                }
            }))
        });
    }
}
