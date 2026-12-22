//! Outermost workspace `Browser` facade, lifecycle wiring, service observers, and desktop commands.

use std::{
    cell::{Cell, RefCell},
    ops::Deref,
    path::PathBuf,
    rc::Rc,
};

#[cfg(test)]
use gds::ui::{drag::ExternalFileDrop, window::WidthTier};
use gds::{
    app::Gds,
    service::desktop::file_manager::{Command, Request},
};
use zgui::prelude::*;
use zgui::reactive::RenderEffect;

use super::super::{
    navigation::{EnrichmentRunner, Navigator},
    operations::PickerOps,
    panes::{
        DragHost, Inspection, MenuHost, TerminalDock,
        inspection::{
            PropertiesWindows,
            thumbnailers::{self, ThumbnailerTarget},
        },
        menus::LocalRevealTarget,
    },
    projection::Rows,
    state::{
        context::{
            BackgroundTaskHost, ChromeLayout, Context, DragState, FilterInputs, FocusAndRefs,
            InspectionHost, LaunchOptions, LazySettings, PromptHost, SidebarChrome, WeakContext,
            Workspace, WorkspaceServices, observe_window_title, resolve_initial_height,
            resolve_initial_widths,
        },
        dock::Dock,
        menus::Menus,
        model::{AddressPresentation, Contents, Pages, State, Tab, TabStrip},
        ui_flags::OpenPickerWindow,
    },
};
#[cfg(test)]
use super::super::{
    operations::{PasteOps, PasteRequest},
    projection::Geometry,
};
use super::view::WorkspaceView;
use crate::{
    entities::{
        location::{Location, places::Places, volumes},
        preferences,
    },
    features::{file_operations::PreviewSession, pick_files},
    shared::lib::clipboard::Clipboard,
};

#[derive(Clone)]
pub(crate) struct Browser {
    ctx: Context,
}

impl Deref for Browser {
    type Target = Context;

    fn deref(&self) -> &Context {
        &self.ctx
    }
}

#[derive(Clone)]
pub(crate) struct WeakBrowser(WeakContext);

impl WeakBrowser {
    pub(crate) fn upgrade(&self) -> Option<Browser> {
        self.0.upgrade().map(Browser::from_context)
    }
}

impl Browser {
    pub(in crate::pages::workspace) fn from_context(ctx: Context) -> Self {
        Self { ctx }
    }

    pub(crate) fn downgrade(&self) -> WeakBrowser {
        WeakBrowser(self.ctx.downgrade())
    }

    pub(crate) fn view(&self) -> AnyView {
        WorkspaceView(&self.ctx).view()
    }

    pub(crate) fn new(
        previews: PreviewSession,
        launch: LaunchOptions,
        volumes: volumes::Service,
        new_window: Rc<dyn Fn(PathBuf)>,
    ) -> Self {
        Self::new_with_output(previews, launch, volumes, new_window, None)
    }

    fn new_with_picker_result(
        previews: PreviewSession,
        launch: LaunchOptions,
        volumes: volumes::Service,
        new_window: Rc<dyn Fn(PathBuf)>,
        result: Rc<dyn Fn(Vec<PathBuf>)>,
    ) -> Self {
        Self::new_with_output(previews, launch, volumes, new_window, Some(result))
    }

    fn new_with_output(
        previews: PreviewSession,
        launch: LaunchOptions,
        volumes: volumes::Service,
        new_window: Rc<dyn Fn(PathBuf)>,
        picker_result: Option<Rc<dyn Fn(Vec<PathBuf>)>>,
    ) -> Self {
        let LaunchOptions {
            places,
            start,
            home,
            picker,
        } = launch;
        let (places, notice) = match places {
            Ok(places) => (places, None),
            Err(error) => (Places::default(), Some(error.to_string())),
        };
        let location = Location::from(start.as_path());
        let mut tabs = if picker.is_none() {
            places
                .pinned
                .iter()
                .enumerate()
                .map(|(index, pinned)| {
                    Tab::new(index as u64 + 1, pinned.clone(), &places, true).restored()
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let active = tabs
            .iter()
            .position(|tab| tab.navigation.location() == &location)
            .unwrap_or_else(|| {
                tabs.push(Tab::new(
                    tabs.len() as u64 + 1,
                    location.clone(),
                    &places,
                    false,
                ));
                tabs.len() - 1
            });
        let next_tab = tabs.len() as u64 + 1;
        let has_portal_title = picker
            .as_ref()
            .and_then(|options| options.portal.as_ref())
            .is_some_and(|request| !request.title.is_empty());
        let save_name = picker
            .as_ref()
            .and_then(|options| options.portal.as_ref())
            .and_then(|request| match &request.mode {
                gds::service::desktop::protocol::chooser::Mode::Save { name } => {
                    Some(name.to_string_lossy().into_owned())
                }
                _ => None,
            })
            .unwrap_or_default();
        let owner = Owner::current()
            .expect("Files workspace is created inside its window owner")
            .child();
        let tasks = Gds::current().tasks().scope().named_child("Files window");
        let connector = crate::features::connect_server::Connector::new((*tasks).clone());
        let preference_service = preferences::Service::current();
        let inspections = InspectionHost::new(gds::ui::file_inspection::Cache::with_scope(
            (*tasks).clone(),
            preference_service.snapshot().files.preview.cache_options(),
        ));
        let terminals = Dock::new();
        let notice = RwSignal::new_local(notice);
        let settings = LazySettings::new(owner.clone(), preference_service.clone(), notice);
        let window = try_use_window();
        let (initial_width, initial_content_width) = resolve_initial_widths(
            window
                .as_ref()
                .map(|win| win.size().get_untracked().width.0),
        );
        let initial_height = resolve_initial_height(
            window
                .as_ref()
                .map(|win| win.size().get_untracked().height.0),
        );
        let window_width = RwSignal::new_local(initial_width);
        let window_height = RwSignal::new_local(initial_height);
        let sidebar = SidebarChrome::new(&owner, window_width);
        let initial_widths = Context::column_widths_map(&places, &location);
        let picker_previews = previews.clone();
        let picker_volumes = volumes.clone();
        let picker_new_window = Rc::clone(&new_window);
        let open_picker_window: OpenPickerWindow = Rc::new(move |title, launch, callback| {
            let Some(windows) = try_use_windows() else {
                return;
            };
            let launch_slot = RefCell::new(Some(launch));
            let previews = picker_previews.clone();
            let volumes = picker_volumes.clone();
            let new_window = Rc::clone(&picker_new_window);
            let window_opts = gds::ui::window::workspace_options(title, None);
            windows.open(window_opts, move || {
                let _ = Gds::current().appearance().install_window_sheet();
                let Some(launch) = launch_slot.borrow_mut().take() else {
                    return AnyView::new(());
                };
                let browser = Browser::new_with_picker_result(
                    previews.clone(),
                    launch,
                    volumes.clone(),
                    Rc::clone(&new_window),
                    Rc::clone(&callback),
                );
                WorkspaceView(&browser.ctx).view()
            });
        });
        let drag = DragState::new(&owner);
        let details_visible = places.details_visible(location.clone());
        let scripts = Gds::current()
            .with(
                gds::app::ApplicationService::<gds::service::context_actions::ScriptsRegistry>::get,
            )
            .unwrap_or_else(|| {
                gds::service::context_actions::ScriptsRegistry::from_catalog(
                    gds::service::context_actions::ScriptCatalog::default(),
                )
            });
        let plugins_js = Gds::current()
            .with(gds::app::ApplicationService::<gds::service::plugins_js::PluginRegistry>::get)
            .unwrap_or_else(|| {
                gds::service::plugins_js::PluginRegistry::from_catalog(
                    gds::service::plugins_js::PluginCatalog::default(),
                )
            });
        let browser = Self::from_context(Context(Rc::new(Workspace {
            alive: Cell::new(true),
            state: RefCell::new(State::new(
                TabStrip::new(tabs, active),
                next_tab,
                home,
                places,
                picker.map(pick_files::Session::new),
            )),
            revision: RwSignal::new_local(0),
            selection: RwSignal::new_local(0),
            chrome: ChromeLayout {
                pages: RwSignal::new_local(Pages::default()),
                window_width,
                window_height,
                content_width: RwSignal::new_local(initial_content_width),
                column_widths: RwSignal::new_local(initial_widths),
                address_presentation: RwSignal::new_local(AddressPresentation::Breadcrumbs),
                settings,
                details: RwSignal::new_local(details_visible),
                details_revision: RwSignal::new_local(0),
                terminal: RwSignal::new_local(false),
                notice,
            },
            sidebar,
            inputs: FilterInputs::new(location.display_address(), save_name),
            focus: FocusAndRefs::new(),
            prompts: PromptHost::new(),
            background: BackgroundTaskHost::new(),
            drag,
            inspections,
            services: WorkspaceServices {
                tasks,
                owner,
                window: window.clone(),
                volumes,
                device_drain_observer_started: Cell::new(false),
                previews,
                archives: gds::service::archive::ArchiveCache::default(),
                clipboard: Clipboard::for_application(&Gds::current()),
                preferences: preference_service,
                scripts,
                plugins_js,
                next_custom_action_id: Cell::new(0),
                terminals,
                connector,
                menus: Menus::new(),
                new_window,
                open_picker_window,
                picker_result,
            },
        })));
        Inspection(&browser).install_dialog_slots();
        DragHost(&browser).install_coordinator();
        browser.0.state.borrow().places.drain_on_close(
            &Gds::current().tasks().scope(),
            browser.services().tasks.token(),
        );
        let weak = browser.downgrade();
        on_cleanup_local(move || {
            if let Some(browser) = weak.upgrade() {
                browser.0.alive.set(false);
                browser.drain_prompt_queue();
                browser.focus().clear_pending_focus();
                browser.cancel_all_background_tasks();
                browser.inspections().retire();
                browser.services().archives.clear_all_passwords();
                browser.services().tasks.cancel();
            }
        });
        if window.is_some() {
            let close = browser.downgrade();
            let guard = on_close_request(move || {
                if let Some(browser) = close.upgrade() {
                    PickerOps(&browser.ctx).cancel_picker();
                }
                CloseResponse::Close
            });
            on_cleanup_local(move || drop(guard));
        }
        if let Some(win) = window {
            let focused = win.focused();
            let clipboard = browser.services().clipboard.clone();
            let focus_effect = RenderEffect::new(move |_| {
                if focused.get() {
                    clipboard.refresh();
                }
            });
            on_cleanup_local(move || drop(focus_effect));

            if !has_portal_title {
                let ready_win = win.clone();
                let title_win = win;
                let prefs = browser.services().preferences.state();
                let presented = ready_win.presented();
                observe_window_title(
                    prefs,
                    move || {
                        let _ = presented.get();
                        ready_win.is_open()
                    },
                    move |title| title_win.set_title(title),
                );
            }
        }
        browser.observe_services();
        TerminalDock(&browser.ctx).observe_terminals();
        PickerOps(&browser.ctx).initialize_picker();
        let ids =
            browser.read_untracked(|state| state.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>());
        let navigator = Navigator(&browser.ctx);
        for id in ids {
            navigator.refresh_tab(id);
        }
        browser.focus_content_after_mount();
        browser
    }

    fn sync_external_thumbnailers(&self, preferences: &preferences::Preferences) {
        let loader = thumbnailers::default_loader();
        let weak = self.downgrade();
        thumbnailers::sync_external_thumbnailers(self, preferences, &loader, move || {
            weak.upgrade()
        });
    }

    fn observe_services(&self) {
        let weak = self.downgrade();
        crate::entities::file::directory::MimeCatalog::observe_reload(move || {
            let Some(browser) = weak.upgrade() else {
                return;
            };
            browser.inspections().with_cache(|cache| cache.clear());
            browser.bump_details_revision();
            Navigator(&browser.ctx).refresh_after_mime_reload();
        });
        let initial_prefs = self.services().preferences.snapshot();
        if initial_prefs.thumbnailers.enabled {
            self.sync_external_thumbnailers(&initial_prefs);
        }
        let previous = RefCell::new(initial_prefs);
        let browser = self.clone();
        let pref_fx = RenderEffect::new(move |_| {
            let preferences = browser.services().preferences.state().get();
            let prior = previous.replace(preferences.clone());
            if prior.files.sidebar.show_quick_access != preferences.files.sidebar.show_quick_access
            {
                browser.sidebar().reveal_quick_access.set(false);
            }
            if prior.files.sidebar.show_volumes != preferences.files.sidebar.show_volumes {
                browser.sidebar().reveal_volumes.set(false);
            }
            TerminalDock(&browser.ctx).apply_terminal_preferences(&preferences);
            if prior.thumbnailers != preferences.thumbnailers {
                browser.sync_external_thumbnailers(&preferences);
            } else if prior.files.preview != preferences.files.preview {
                let external = browser
                    .inspections()
                    .external_thumbnailers()
                    .borrow()
                    .clone();
                browser.inspections().with_cache(|cache| {
                    cache.reconfigure(preferences.files.preview.cache_options_with(external));
                });
                browser.bump_details_revision();
                browser.changed();
            }
            if prior.files.show_hidden != preferences.files.show_hidden
                || prior.files.watching != preferences.files.watching
                || prior.files.streaming != preferences.files.streaming
            {
                let ids = browser
                    .0
                    .state
                    .borrow()
                    .tabs
                    .iter()
                    .filter(|tab| {
                        matches!(
                            tab.contents,
                            Contents::Directory
                                | Contents::Remote { .. }
                                | Contents::Archive { .. }
                        )
                    })
                    .map(|tab| tab.id)
                    .collect::<Vec<_>>();
                let navigator = Navigator(&browser.ctx);
                for id in ids {
                    navigator.refresh_tab(id);
                }
            } else if prior.files.enrichment != preferences.files.enrichment
                || prior.files.probe_budget != preferences.files.probe_budget
            {
                let reset_running = prior.files.enrichment.content_probing
                    != preferences.files.enrichment.content_probing;
                let ids = {
                    let mut state = browser.0.state.borrow_mut();
                    state
                        .tabs
                        .iter_mut()
                        .map(|tab| {
                            if reset_running {
                                tab.enrichment = None;
                            }
                            tab.id
                        })
                        .collect::<Vec<_>>()
                };
                let enrichment = EnrichmentRunner(&browser.ctx);
                for id in ids {
                    enrichment.enrich_directory(id);
                }
            }
            if prior.tags != preferences.tags {
                let ids = browser
                    .0
                    .state
                    .borrow()
                    .tabs
                    .iter()
                    .filter(|tab| matches!(tab.navigation.location(), Location::Tags(_)))
                    .map(|tab| tab.id)
                    .collect::<Vec<_>>();
                let navigator = Navigator(&browser.ctx);
                for id in ids {
                    navigator.refresh_tab(id);
                }
            }
        });
        on_cleanup_local(move || drop(pref_fx));

        let browser = self.clone();
        let volume_fx = RenderEffect::new(move |_| {
            let _ = browser.services().volumes.snapshot();
            let rows = Rows(&browser.ctx);
            let (collections, restored) = {
                let state = browser.0.state.borrow();
                let collections = state
                    .tabs
                    .iter()
                    .filter(|tab| matches!(tab.contents, Contents::Volumes))
                    .map(|tab| tab.id)
                    .collect::<Vec<_>>();
                let tab = state.tab();
                let navigation = &tab.navigation;
                let location = navigation.location();
                let restored = matches!(location, Location::Volume { .. })
                    && navigation.path().is_none()
                    && navigation.pending_path().is_none()
                    && navigation
                        .pending_location()
                        .is_none_or(|pending| pending == location)
                    && rows.resolve_path(location).is_some();
                (collections, restored.then_some(tab.id))
            };
            for id in collections {
                rows.reproject(id);
            }
            if let Some(id) = restored {
                Navigator(&browser.ctx).refresh_tab(id);
            }
        });
        on_cleanup_local(move || drop(volume_fx));

        let browser = self.clone();
        let lang_fx = RenderEffect::new(move |_| {
            let _ = gds::app::Gds::current().i18n().language();
            let ids = browser
                .0
                .state
                .borrow()
                .tabs
                .iter()
                .filter(|tab| tab.sort.key == crate::entities::file::sorting::Key::DetailedType)
                .map(|tab| tab.id)
                .collect::<Vec<_>>();
            let rows = Rows(&browser.ctx);
            for id in ids {
                rows.reproject(id);
            }
        });
        on_cleanup_local(move || drop(lang_fx));
        self.ctx.bind_places_sync();
    }

    pub(crate) fn apply_desktop_command(&self, properties: &PropertiesWindows, command: Command) {
        if self.read_untracked(|state| state.picker.is_some()) {
            return;
        }
        match command.request {
            Request::Activate { .. } => {
                self.show_files();
                self.focus_content();
                if let Some(window) = &self.services().window {
                    if !command.startup_id.is_empty() {
                        gds::ui::window::activate_with_token(window, &command.startup_id);
                    } else {
                        window.focus();
                    }
                }
            }
            Request::ShowProperties { paths } => {
                properties.open(paths, &command.startup_id);
            }
            Request::OpenLocations { uris, new_window } => {
                self.open_locations(uris, new_window, &command.startup_id);
            }
            Request::ShowFolders { uris } => {
                self.open_locations(uris, false, &command.startup_id);
            }
            Request::NewWindow { directory } => {
                self.apply_local_targets(
                    LocalRevealTarget::folders(vec![directory]),
                    &command.startup_id,
                );
            }
            Request::ShowItems { paths } => {
                self.apply_local_targets(LocalRevealTarget::items(paths), &command.startup_id);
            }
        }
    }

    fn open_locations(&self, uris: Vec<String>, replace_first: bool, startup_id: &str) {
        let navigator = Navigator(&self.ctx);
        self.show_files();
        let mut locations = Vec::with_capacity(uris.len());
        let parser = crate::entities::location::scheme::Parser::default();
        for uri in uris {
            match parser.parse(&uri) {
                Ok(location) => {
                    let location = match location {
                        Location::Directory(ref raw_path) => {
                            let path = std::path::Path::new(raw_path);
                            if path.is_file()
                                && gds::service::archive::detect_format(path)
                                    .ok()
                                    .flatten()
                                    .is_some()
                            {
                                Location::Archive(gds::service::archive::ArchiveAddress::root(path))
                            } else {
                                location
                            }
                        }
                        other => other,
                    };
                    if !locations.contains(&location) {
                        locations.push(location);
                    }
                }
                Err(error) => self.report_notice(error.to_string()),
            }
        }
        for (index, location) in locations.into_iter().enumerate() {
            if replace_first && index == 0 {
                navigator.open(location);
                continue;
            }
            let existing = self.read_untracked(|state| {
                state
                    .tabs
                    .iter()
                    .position(|tab| tab.navigation.location() == &location)
            });
            if let Some(tab_index) = existing {
                navigator.select_tab(tab_index);
            } else {
                navigator.new_tab(Some(location));
            }
        }
        self.focus_content();
        if !startup_id.is_empty()
            && let Some(window) = &self.services().window
        {
            gds::ui::window::activate_with_token(window, startup_id);
        }
    }

    fn apply_local_targets(&self, targets: Vec<LocalRevealTarget>, startup_id: &str) {
        MenuHost(&self.ctx).reveal_local_targets(targets);
        if !startup_id.is_empty()
            && let Some(window) = &self.services().window
        {
            gds::ui::window::activate_with_token(window, startup_id);
        }
    }
}

#[cfg(test)]
impl Browser {
    pub(in crate::pages::workspace) fn context(&self) -> &Context {
        &self.ctx
    }

    pub(in crate::pages::workspace) fn width_tier_untracked(&self) -> WidthTier {
        Geometry(&self.ctx).width_tier_untracked()
    }

    pub(in crate::pages::workspace) fn handle_external_file_drop(
        &self,
        destination: PathBuf,
        drop: ExternalFileDrop,
    ) {
        PasteOps(&self.ctx).handle_external_file_drop(destination, drop);
    }

    pub(in crate::pages::workspace) fn inspect_paste(&self, request: PasteRequest) {
        PasteOps(&self.ctx).inspect_paste(request);
    }
}

impl ThumbnailerTarget for Browser {
    fn external_thumbnailers(
        &self,
    ) -> &RefCell<Option<std::sync::Arc<gds::service::file_inspection::ExternalThumbnailers>>> {
        self.inspections().external_thumbnailers()
    }

    fn external_thumbnailer_probe(&self) -> &RefCell<Option<gds::service::task_manager::Owner>> {
        self.inspections().external_thumbnailer_probe()
    }

    fn external_thumbnailer_gen(&self) -> &Cell<u64> {
        self.inspections().external_thumbnailer_gen()
    }

    fn thumbnailer_scope(&self) -> gds::service::task_manager::Scope {
        self.scope()
    }

    fn thumbnailer_owner(&self) -> &zgui::reactive::Owner {
        &self.services().owner
    }

    fn thumbnailer_preferences(&self) -> &preferences::Service {
        &self.services().preferences
    }

    fn apply_external_thumbnailers(
        &self,
        preferences: &preferences::Preferences,
        external: Option<std::sync::Arc<gds::service::file_inspection::ExternalThumbnailers>>,
    ) {
        self.inspections().with_cache(|cache| {
            cache.reconfigure(preferences.files.preview.cache_options_with(external));
        });
        self.bump_details_revision();
        self.changed();
    }

    fn report_thumbnailer_error(&self, message: String) {
        self.report_notice(message);
    }
}

#[cfg(test)]
mod tests;
