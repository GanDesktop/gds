//! Application-owned native windows and desktop request routing.

use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc};

use gds::{
    app::Gds,
    service::{
        desktop::file_manager::{Command, Request},
        task_manager::Scope,
    },
};
use zgui::prelude::*;
use zgui::reactive::{Owner, on_cleanup_local};

use crate::{
    entities::location::{
        places::{Error as PlacesError, Places, Storage},
        volumes,
    },
    features::{file_operations::PreviewSession, pick_files as picker},
    pages::workspace::{Browser, LaunchOptions, PropertiesWindows, WeakBrowser},
};

#[derive(Clone)]
pub(super) struct Host(Rc<Windows>);

struct Windows {
    app_id: &'static str,
    properties: PropertiesWindows,
    previews: PreviewSession,
    tasks: Scope,
    home: PathBuf,
    storage: Arc<Storage>,
    volumes: volumes::Service,
    keep_alive: bool,
    startup_token: RefCell<Option<String>>,
    state: RefCell<State>,
}

struct State {
    windows: Vec<OpenWindow>,
    pending: usize,
}

#[derive(Clone)]
struct OpenWindow {
    handle: WindowHandle,
    owner: Owner,
    browser: WeakBrowser,
}

impl OpenWindow {
    fn browser(&self) -> Option<Browser> {
        self.browser.upgrade()
    }

    fn active(&self) -> bool {
        self.handle.is_open()
            && self.handle.focused().get_untracked()
            && self.browser.upgrade().is_some()
    }

    fn apply(&self, properties: &PropertiesWindows, command: Command) {
        if let Some(browser) = self.browser() {
            self.owner
                .with(|| browser.apply_desktop_command(properties, command));
        }
    }
}

impl Host {
    pub fn new(
        app_id: &'static str,
        previews: PreviewSession,
        tasks: Scope,
        home: PathBuf,
        storage: Arc<Storage>,
        keep_alive: bool,
    ) -> Self {
        let volumes = volumes::Service::new(tasks.clone());
        Self(Rc::new(Windows {
            app_id,
            properties: PropertiesWindows::default(),
            previews,
            tasks,
            home,
            storage,
            volumes,
            keep_alive,
            startup_token: RefCell::new(
                std::env::var("XDG_ACTIVATION_TOKEN")
                    .ok()
                    .filter(|token| !token.is_empty()),
            ),
            state: RefCell::new(State {
                windows: Vec::new(),
                pending: 0,
            }),
        }))
    }

    pub fn open_initial(
        &self,
        places: Result<Places, PlacesError>,
        start: PathBuf,
        locations: Vec<crate::entities::location::Location>,
        picker: Option<picker::Options>,
    ) {
        let command = if locations.len() > 1
            || locations
                .first()
                .is_some_and(|loc| loc.local_path() != Some(start.as_path()))
        {
            let uris: Vec<String> = locations.iter().filter_map(|loc| loc.uri().ok()).collect();
            (!uris.is_empty()).then(|| Command {
                request: Request::OpenLocations {
                    uris,
                    new_window: true,
                },
                startup_id: String::new(),
            })
        } else {
            None
        };
        self.open(
            LaunchOptions {
                places,
                start,
                home: self.0.home.clone(),
                picker,
            },
            command,
            true,
        );
    }

    fn open(&self, launch: LaunchOptions, command: Option<Command>, initial: bool) {
        if self.0.tasks.token().is_cancelled() {
            return;
        }
        let Some(windows) = try_use_windows() else {
            return;
        };
        let portal = launch
            .picker
            .as_ref()
            .and_then(|options| options.portal.as_ref());
        let title = portal
            .map(|request| request.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| gds::i18n::text_untracked("app-title"));
        let parent = portal
            .map(|request| (request.parent_window.clone(), request.modal))
            .filter(|(parent, _)| !parent.is_empty());
        let picking = launch.picker.is_some();
        let startup_token = initial
            .then(|| self.0.startup_token.borrow_mut().take())
            .flatten();
        let activation_token = command
            .as_ref()
            .and_then(|cmd| (!cmd.startup_id.is_empty()).then(|| cmd.startup_id.clone()))
            .or(startup_token);
        let mut options = gds::ui::window::workspace_options(title, Some(self.0.app_id));
        if let Some((parent, modal)) = parent {
            options = options.with_external_parent(parent, modal);
        }
        if let Some(token) = activation_token {
            options = options.with_activation_token(token);
        }

        let host = self.clone();
        self.0.state.borrow_mut().pending += 1;

        let launch_slot = RefCell::new(Some(launch));
        let command_slot = RefCell::new(command);
        let runtime_windows = windows.clone();

        windows.open(options, move || {
            let launch = launch_slot
                .borrow_mut()
                .take()
                .expect("window builder invoked more than once without launch options");
            let window = use_window();
            let id = window.id();
            let owner = Owner::current().expect("window builder has a reactive owner");
            let _ = Gds::current().appearance().install_window_sheet();

            let request_host = host.clone();
            let cleanup_host = host.clone();
            let quit_windows = runtime_windows.clone();
            let browser = Browser::new(
                host.0.previews.clone(),
                launch,
                host.0.volumes.clone(),
                Rc::new(move |start| request_host.request(start, None)),
            );
            {
                let mut state = host.0.state.borrow_mut();
                state.pending = state.pending.saturating_sub(1);
                state.windows.push(OpenWindow {
                    handle: window.clone(),
                    owner,
                    browser: browser.downgrade(),
                });
            }
            if let Some(command) = command_slot.borrow_mut().take() {
                browser.apply_desktop_command(&host.0.properties, command);
            }
            on_cleanup_local(move || cleanup_host.closed(id, picking, &quit_windows));
            browser.view()
        });
    }

    fn closed(&self, id: WindowId, picking: bool, windows: &zgui::runtime::Windows) {
        let idle = {
            let mut state = self.0.state.borrow_mut();
            state
                .windows
                .retain(|window| window.handle.id() != id && window.handle.is_open());
            state.windows.is_empty() && state.pending == 0
        };
        if picking || (idle && !self.0.keep_alive) {
            windows.quit();
        }
    }

    fn request(&self, start: PathBuf, command: Option<Command>) {
        self.0.state.borrow_mut().pending += 1;
        let host = self.clone();
        let tasks = self.0.tasks.clone();
        let storage = self.0.storage.clone();
        Gds::current().with(|| {
            Gds::current().tasks().spawn_ui(
                "Load window locations",
                async move { storage.load(&tasks).await },
                move |result| {
                    {
                        let mut state = host.0.state.borrow_mut();
                        state.pending = state.pending.saturating_sub(1);
                    }
                    let places = result.unwrap_or_else(|error| Err(error.into()));
                    host.open(
                        LaunchOptions {
                            places,
                            start,
                            home: host.0.home.clone(),
                            picker: None,
                        },
                        command,
                        false,
                    );
                },
            );
        });
    }

    fn existing_window(&self) -> Option<OpenWindow> {
        let candidates = self.0.state.borrow().windows.clone();
        candidates
            .iter()
            .rev()
            .find(|window| window.active())
            .or_else(|| {
                candidates
                    .iter()
                    .rev()
                    .find(|window| window.handle.is_open() && window.browser().is_some())
            })
            .cloned()
    }

    fn first_local_uri_path(uris: &[String]) -> Option<PathBuf> {
        let parser = crate::entities::location::scheme::Parser::default();
        uris.iter().find_map(|uri| {
            let loc = parser.parse(uri).ok()?;
            let path = loc.local_path()?;
            if path.is_file() {
                path.parent().map(std::path::Path::to_path_buf)
            } else {
                Some(path.to_path_buf())
            }
        })
    }

    pub fn dispatch_desktop(&self, command: Command) {
        let Command {
            request,
            startup_id,
        } = command;
        let (request, start) = match request {
            Request::ShowProperties { paths } => {
                // Standalone properties windows are self-contained and must not spawn, focus, or
                // mutate tabs/details state in any main browser window.
                self.0.properties.open(paths, &startup_id);
                return;
            }
            Request::Activate { new_window } => {
                let request = Request::Activate { new_window };
                if !new_window && let Some(window) = self.existing_window() {
                    window.apply(
                        &self.0.properties,
                        Command {
                            request,
                            startup_id,
                        },
                    );
                    return;
                }
                (request, None)
            }
            Request::NewWindow { directory } => {
                let start = Some(directory.clone());
                (Request::NewWindow { directory }, start)
            }
            Request::OpenLocations { uris, new_window } => {
                if !new_window && let Some(window) = self.existing_window() {
                    window.apply(
                        &self.0.properties,
                        Command {
                            request: Request::OpenLocations { uris, new_window },
                            startup_id,
                        },
                    );
                    return;
                }
                let start = Self::first_local_uri_path(&uris);
                (
                    Request::OpenLocations {
                        uris,
                        new_window: true,
                    },
                    start,
                )
            }
            Request::ShowFolders { uris } => {
                if let Some(window) = self.existing_window() {
                    window.apply(
                        &self.0.properties,
                        Command {
                            request: Request::ShowFolders { uris },
                            startup_id,
                        },
                    );
                    return;
                }
                let start = Self::first_local_uri_path(&uris);
                (
                    Request::OpenLocations {
                        uris,
                        new_window: true,
                    },
                    start,
                )
            }
            Request::ShowItems { paths } => {
                if let Some(window) = self.existing_window() {
                    window.apply(
                        &self.0.properties,
                        Command {
                            request: Request::ShowItems { paths },
                            startup_id,
                        },
                    );
                    return;
                }
                let start = paths
                    .first()
                    .map(|path| path.parent().unwrap_or(path).to_path_buf());
                (Request::ShowItems { paths }, start)
            }
        };
        let start = start.unwrap_or_else(|| self.0.home.clone());
        self.request(
            start,
            Some(Command {
                request,
                startup_id,
            }),
        );
    }
}
