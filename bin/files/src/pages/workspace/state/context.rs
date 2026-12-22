//! Window-owned workspace context and UI-independent reactive state operations.

mod chrome;
mod places;
mod prompts;
mod tasks;

use std::{
    cell::{Cell, RefCell},
    future::Future,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

use gds::service::{
    context_actions::ScriptsRegistry,
    file_inspection::ExternalThumbnailers,
    plugins_js::PluginRegistry,
    task_manager::{Owner as TaskOwner, Scope},
};
use zgui::prelude::*;

pub(in crate::pages::workspace) use super::drag_sources::DragSources;
pub(in crate::pages::workspace) use super::ui_flags::FilterFocusMode;
pub(crate) use super::ui_flags::LaunchOptions;
use super::{dock::Dock, menus::Menus, model::State, ui_flags::OpenPickerWindow};
pub(in crate::pages::workspace) use chrome::{
    ChromeLayout, FilterInputs, FocusAndRefs, LazySettings, SidebarChrome, local_memo,
    observe_window_title, resolve_initial_height, resolve_initial_widths,
};
#[cfg(test)]
pub(in crate::pages::workspace) use chrome::{
    DEFAULT_WINDOW_WIDTH, sample_workspace_sidebar, should_notify_for_window_focus,
};
pub(in crate::pages::workspace) use prompts::PromptHost;
#[cfg(test)]
pub(in crate::pages::workspace) use tasks::AtomicTaskLease;
pub(in crate::pages::workspace) use tasks::{BackgroundTaskHost, CancellableTaskLease};

use crate::entities::{location::volumes, preferences};

/// Window-scoped drag source registration and native drag-in-flight flag.
pub(in crate::pages::workspace) struct DragState {
    pub sources: DragSources,
    pub native_active: Cell<bool>,
}

impl DragState {
    pub(in crate::pages::workspace) fn new(owner: &Owner) -> Self {
        Self {
            sources: owner.with(|| DragSources::for_application(&gds::app::Gds::current())),
            native_active: Cell::new(false),
        }
    }
}

/// Window-owned file inspection cache and external thumbnailer loader state.
pub(in crate::pages::workspace) struct InspectionHost {
    cache: RwSignal<gds::ui::file_inspection::Cache, LocalStorage>,
    external_thumbnailers: RefCell<Option<Arc<ExternalThumbnailers>>>,
    external_thumbnailer_probe: RefCell<Option<TaskOwner>>,
    external_thumbnailer_gen: Cell<u64>,
}

impl InspectionHost {
    pub(in crate::pages::workspace) fn new(cache: gds::ui::file_inspection::Cache) -> Self {
        Self {
            cache: RwSignal::new_local(cache),
            external_thumbnailers: RefCell::new(None),
            external_thumbnailer_probe: RefCell::new(None),
            external_thumbnailer_gen: Cell::new(0),
        }
    }

    pub(in crate::pages::workspace) fn cache(&self) -> gds::ui::file_inspection::Cache {
        self.cache.get_untracked()
    }

    pub(in crate::pages::workspace) fn with_cache<R>(
        &self,
        f: impl FnOnce(&gds::ui::file_inspection::Cache) -> R,
    ) -> R {
        self.cache.with_untracked(f)
    }

    pub(in crate::pages::workspace) fn external_thumbnailers(
        &self,
    ) -> &RefCell<Option<Arc<ExternalThumbnailers>>> {
        &self.external_thumbnailers
    }

    pub(in crate::pages::workspace) fn external_thumbnailer_probe(
        &self,
    ) -> &RefCell<Option<TaskOwner>> {
        &self.external_thumbnailer_probe
    }

    pub(in crate::pages::workspace) fn external_thumbnailer_gen(&self) -> &Cell<u64> {
        &self.external_thumbnailer_gen
    }

    pub(in crate::pages::workspace) fn retire(&self) {
        *self.external_thumbnailer_probe.borrow_mut() = None;
        self.cache
            .with_untracked(gds::ui::file_inspection::Cache::retire);
    }
}

/// Runtime owners, platform handles, domain services, and window callbacks for one workspace.
pub(in crate::pages::workspace) struct WorkspaceServices {
    pub tasks: TaskOwner,
    pub owner: Owner,
    pub window: Option<WindowHandle>,
    pub volumes: volumes::Service,
    pub device_drain_observer_started: Cell<bool>,
    pub previews: crate::features::file_operations::PreviewSession,
    pub archives: gds::service::archive::ArchiveCache,
    pub clipboard: crate::shared::lib::clipboard::Clipboard,
    pub preferences: preferences::Service,
    pub scripts: ScriptsRegistry,
    pub plugins_js: PluginRegistry,
    pub next_custom_action_id: Cell<u64>,
    pub terminals: Dock,
    pub connector: crate::features::connect_server::Connector,
    pub menus: Menus,
    pub new_window: Rc<dyn Fn(PathBuf)>,
    pub open_picker_window: OpenPickerWindow,
    pub picker_result: Option<Rc<dyn Fn(Vec<PathBuf>)>>,
}

pub(in crate::pages::workspace) struct Workspace {
    pub alive: Cell<bool>,
    pub state: RefCell<State>,
    pub revision: RwSignal<u64, LocalStorage>,
    pub selection: RwSignal<u64, LocalStorage>,
    pub chrome: ChromeLayout,
    pub sidebar: SidebarChrome,
    pub inputs: FilterInputs,
    pub focus: FocusAndRefs,
    pub prompts: PromptHost,
    pub background: BackgroundTaskHost,
    pub drag: DragState,
    pub inspections: InspectionHost,
    pub services: WorkspaceServices,
}

#[derive(Clone)]
pub(crate) struct Context(pub(in crate::pages::workspace) Rc<Workspace>);

#[derive(Clone)]
pub(in crate::pages::workspace) struct WeakContext(Weak<Workspace>);

impl WeakContext {
    pub(in crate::pages::workspace) fn upgrade(&self) -> Option<Context> {
        self.0
            .upgrade()
            .map(Context)
            .filter(|ctx| ctx.0.alive.get())
    }
}

impl Context {
    pub(in crate::pages::workspace) fn downgrade(&self) -> WeakContext {
        WeakContext(Rc::downgrade(&self.0))
    }

    pub(in crate::pages::workspace) fn chrome(&self) -> &ChromeLayout {
        &self.0.chrome
    }

    pub(in crate::pages::workspace) fn sidebar(&self) -> &SidebarChrome {
        &self.0.sidebar
    }

    pub(in crate::pages::workspace) fn inputs(&self) -> &FilterInputs {
        &self.0.inputs
    }

    pub(in crate::pages::workspace) fn focus(&self) -> &FocusAndRefs {
        &self.0.focus
    }

    pub(in crate::pages::workspace) fn prompts(&self) -> &PromptHost {
        &self.0.prompts
    }

    pub(in crate::pages::workspace) fn drag(&self) -> &DragState {
        &self.0.drag
    }

    pub(in crate::pages::workspace) fn inspections(&self) -> &InspectionHost {
        &self.0.inspections
    }

    pub(in crate::pages::workspace) fn services(&self) -> &WorkspaceServices {
        &self.0.services
    }

    pub(in crate::pages::workspace) fn reset_typeahead(&self) {
        self.0.focus.reset_typeahead();
    }

    pub(in crate::pages::workspace) fn track(&self) {
        let _ = self.0.revision.get();
        let _ = self.0.selection.get();
    }

    pub(in crate::pages::workspace) fn changed(&self) {
        self.0
            .revision
            .update(|revision| *revision = revision.wrapping_add(1));
    }

    pub(in crate::pages::workspace) fn bump_details_revision(&self) {
        self.0
            .chrome
            .details_revision
            .update(|revision| *revision = revision.wrapping_add(1));
    }

    pub(in crate::pages::workspace) fn read<R>(&self, read: impl FnOnce(&State) -> R) -> R {
        self.track();
        read(&self.0.state.borrow())
    }

    pub(in crate::pages::workspace) fn read_structure<R>(
        &self,
        read: impl FnOnce(&State) -> R,
    ) -> R {
        let _ = self.0.revision.get();
        read(&self.0.state.borrow())
    }

    pub(in crate::pages::workspace) fn read_untracked<R>(
        &self,
        read: impl FnOnce(&State) -> R,
    ) -> R {
        read(&self.0.state.borrow())
    }

    pub(in crate::pages::workspace) fn is_active_tab(&self, id: u64) -> bool {
        self.read_untracked(|state| state.tab().id == id)
    }

    pub(in crate::pages::workspace) fn update_selection<R>(
        &self,
        edit: impl FnOnce(&mut State) -> R,
    ) -> R {
        let result = edit(&mut self.0.state.borrow_mut());
        self.0
            .selection
            .update(|revision| *revision = revision.wrapping_add(1));
        result
    }

    pub(in crate::pages::workspace) fn update<R>(&self, edit: impl FnOnce(&mut State) -> R) -> R {
        let value = edit(&mut self.0.state.borrow_mut());
        self.changed();
        value
    }

    pub(in crate::pages::workspace) fn scope(&self) -> Scope {
        (*self.0.services.tasks).clone()
    }

    pub(in crate::pages::workspace) fn work<T: Send + 'static>(
        &self,
        name: &'static str,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        finished: impl FnOnce(&Context, Result<T, String>) + 'static,
    ) {
        let ctx = self.downgrade();
        let task = self.0.services.tasks.spawn_named(name, work);
        self.0.services.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(std::convert::identity);
                if let Some(ctx) = ctx.upgrade() {
                    finished(&ctx, result);
                }
            }));
        });
    }

    pub(in crate::pages::workspace) fn blocking<T: Send + 'static>(
        &self,
        name: &'static str,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        finished: impl FnOnce(&Context, Result<T, String>) + 'static,
    ) {
        let ctx = self.downgrade();
        let task = self.0.services.tasks.spawn_blocking_named(name, work);
        self.0.services.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(std::convert::identity);
                if let Some(ctx) = ctx.upgrade() {
                    finished(&ctx, result);
                }
            }));
        });
    }
}
