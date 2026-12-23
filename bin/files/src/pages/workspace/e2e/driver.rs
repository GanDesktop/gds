//! Headless `zgui` Files workspace bootstrap and scenario helpers, delegating generic harness
//! driving to `gds::e2e::driver`.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use gds::app::Gds;
use gds::i18n::Language;
use zgui::app::app;
use zgui::geom::{CssPx, Point};
use zgui::platform::AppHandler;
use zgui::vocab::Role;
use zgui_platform_headless::Harness;

use crate::entities::location::{places::Places, volumes};
use crate::entities::preferences::{Preferences, Service as PreferencesService};
use crate::features::file_operations::PreviewSession;
use crate::pages::workspace::{Browser, LaunchOptions};
use crate::shared::{APP_ID, APP_NAME, i18n as files_i18n};

use super::a11y::SemanticStore;
use super::capture::{CaptureRegistry, CaptureState, renderer_factory, write_snapshot_files};

pub(super) use gds::e2e::driver::{
    close_secondary, open_secondary_and_wait, pump_frames, send_click, send_click_on,
    send_click_with_modifiers, send_key, type_chars, wait_until_settled as wait_until,
};

pub(super) const WINDOW_WIDTH: f32 = 1280.0;
pub(super) const WINDOW_HEIGHT: f32 = 900.0;
pub(super) const GALLERY_WIDTH: f32 = 1280.0;
pub(super) const GALLERY_HEIGHT: f32 = 800.0;
pub(super) const COMPACT_WIDTH: f32 = 860.0;
pub(super) const COMPACT_HEIGHT: f32 = 640.0;

pub(super) struct WorkspaceLaunch {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) start_dir: PathBuf,
    pub(super) home_dir: PathBuf,
    pub(super) preferences: Preferences,
    pub(super) build_context: &'static str,
    pub(super) harness_error: &'static str,
    pub(super) after_context: Option<Box<dyn FnOnce()>>,
}

pub(super) struct HeadlessSession<'a> {
    pub(super) harness: &'a mut Harness<Box<dyn AppHandler>>,
    pub(super) browser: Browser,
    pub(super) registry: &'a CaptureRegistry,
}

pub(super) fn run_headless_workspace(
    launch: WorkspaceLaunch,
    mount: impl FnOnce() -> Gds + 'static,
    previews: PreviewSession,
    scenario: impl FnOnce(HeadlessSession<'_>) -> Result<()>,
) -> Result<()> {
    let WorkspaceLaunch {
        width,
        height,
        start_dir,
        home_dir,
        preferences,
        build_context,
        harness_error,
        after_context,
    } = launch;

    let registry = CaptureRegistry::default();
    let registry_for_scenario = registry.clone();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let browser_for_view = Rc::clone(&browser_slot);

    let handler = app()
        .with_title(APP_NAME)
        .with_application_id(APP_ID)
        .with_size(width, height)
        .with_renderer(renderer_factory(registry))
        .with_context(move || {
            let gds = mount();
            let scope = gds.tasks().scope();
            gds.appearance().motion().set_enabled(false);
            let _ = gds.appearance().theme().apply(&preferences.appearance);
            if let Ok(catalog) = files_i18n::prepare(Language::English) {
                gds.i18n().install_catalog(catalog);
            }
            let _ = PreferencesService::install(preferences, &scope);
            if let Some(after) = after_context {
                after();
            }
        })
        .into_handler(move || {
            let _ = Gds::current().appearance().install_window_sheet();
            let root_scope = Gds::current().tasks().scope();
            let volumes = volumes::Service::new(root_scope);
            let places = Places::default();
            let browser = Browser::new(
                previews.clone(),
                LaunchOptions {
                    places: Ok(places),
                    start: start_dir.clone(),
                    home: home_dir.clone(),
                    picker: None,
                },
                volumes,
                Rc::new(|_| {}),
            );
            *browser_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .context(build_context)?;

    gds::e2e::driver::drive_headless(handler, harness_error, move |harness| {
        let browser = browser_slot
            .borrow()
            .clone()
            .context("Files Browser was not constructed")?;
        scenario(HeadlessSession {
            harness,
            browser,
            registry: &registry_for_scenario,
        })
    })
}

pub(super) fn park_pointer(harness: &mut Harness<Box<dyn AppHandler>>, ts: &Cell<u64>) {
    gds::e2e::driver::send_hover(harness, Point::new(CssPx(980.0), CssPx(640.0)), ts);
}

pub(super) fn capture_checkpoint(
    name: &str,
    harness: &mut Harness<Box<dyn AppHandler>>,
    semantic: &mut SemanticStore,
    capture: &Rc<RefCell<CaptureState>>,
    artifacts: &Path,
) -> Result<()> {
    pump_frames(harness);
    semantic.ingest_from(harness);
    ensure!(
        !semantic.has_role(Role::Dialog),
        "checkpoint {name}: unexpected open Role::Dialog remained mounted"
    );
    write_snapshot_files(name, semantic, capture, artifacts)
}
