//! Shared headless `zgui` workspace bootstrap and input/synchronization helpers.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use gds::app::Gds;
use gds::i18n::Language;
use zgui::app::app;
use zgui::geom::{Css, CssPx, Point};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent, SurfaceId};
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use crate::entities::location::{places::Places, volumes};
use crate::entities::preferences::{Preferences, Service as PreferencesService};
use crate::features::file_operations::PreviewSession;
use crate::pages::workspace::{Browser, LaunchOptions};
use crate::shared::{APP_ID, APP_NAME, i18n as files_i18n};

use super::a11y::SemanticStore;
use super::capture::{CaptureRegistry, CaptureState, renderer_factory, write_snapshot_files};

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

    let scenario_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let scenario_error_out = Rc::clone(&scenario_error);

    handler
        .drive(move |app| -> std::result::Result<(), PlatformError> {
            let mut harness = Harness::new(app);
            harness.redraw_on_configure(true);
            if let Some(offscreen) = harness.platform().offscreens().first() {
                offscreen.set_a11y_listener(true);
            }
            harness.deliver_to_first(SurfaceEvent::Focused(true));
            pump_frames(&mut harness);

            let result = (|| -> Result<()> {
                let browser = browser_slot
                    .borrow()
                    .clone()
                    .context("Files Browser was not constructed")?;
                scenario(HeadlessSession {
                    harness: &mut harness,
                    browser,
                    registry: &registry_for_scenario,
                })
            })();

            if let Err(err) = result {
                *scenario_error_out.borrow_mut() = Some(err);
            }
            harness.shut_down();
            Ok(())
        })
        .map_err(|error| anyhow::anyhow!("{harness_error}: {error}"))?;

    if let Some(err) = scenario_error.borrow_mut().take() {
        return Err(err);
    }
    Ok(())
}

pub(super) fn pump_frames(harness: &mut Harness<Box<dyn AppHandler>>) {
    for _ in 0..8 {
        harness.pump();
        harness.advance(Duration::from_millis(30));
        harness.pump();
    }
}

pub(super) fn send_click(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    button: PointerButton,
    ts: &Cell<u64>,
) {
    send_click_with_modifiers(harness, pos, button, Modifiers::NONE, ts);
}

pub(super) fn send_click_with_modifiers(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    button: PointerButton,
    modifiers: Modifiers,
    ts: &Cell<u64>,
) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    for (action, event) in [
        (PointerAction::Moved, PointerEvent::mouse(pos)),
        (
            PointerAction::Pressed,
            PointerEvent::mouse(pos).with_button(button),
        ),
        (
            PointerAction::Released,
            PointerEvent::mouse(pos).with_button(button),
        ),
    ] {
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action,
            event,
            modifiers,
            timestamp: now,
        });
        harness.pump();
    }
    pump_frames(harness);
}

pub(super) fn send_click_on(
    harness: &mut Harness<Box<dyn AppHandler>>,
    surface: SurfaceId,
    pos: Point<CssPx, Css>,
    button: PointerButton,
    ts: &Cell<u64>,
) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    for (action, event) in [
        (PointerAction::Moved, PointerEvent::mouse(pos)),
        (
            PointerAction::Pressed,
            PointerEvent::mouse(pos).with_button(button),
        ),
        (
            PointerAction::Released,
            PointerEvent::mouse(pos).with_button(button),
        ),
    ] {
        harness.deliver(
            surface,
            SurfaceEvent::Pointer {
                action,
                event,
                modifiers: Modifiers::NONE,
                timestamp: now,
            },
        );
        harness.pump();
    }
    pump_frames(harness);
}

pub(super) fn park_pointer(harness: &mut Harness<Box<dyn AppHandler>>, ts: &Cell<u64>) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Moved,
        event: PointerEvent::mouse(Point::new(CssPx(980.0), CssPx(640.0))),
        modifiers: Modifiers::NONE,
        timestamp: now,
    });
    pump_frames(harness);
}

pub(super) fn send_key(
    harness: &mut Harness<Box<dyn AppHandler>>,
    event: KeyEvent,
    modifiers: Modifiers,
    ts: &Cell<u64>,
) {
    let down_ts = Timestamp::from_origin(Duration::from_millis(ts.get()));
    let up_ts = Timestamp::from_origin(Duration::from_millis(ts.get() + 8));
    ts.set(ts.get() + 16);
    harness.deliver_to_first(SurfaceEvent::Key {
        state: KeyState::Pressed,
        event: event.clone(),
        modifiers,
        timestamp: down_ts,
    });
    harness.deliver_to_first(SurfaceEvent::Key {
        state: KeyState::Released,
        event,
        modifiers: Modifiers::NONE,
        timestamp: up_ts,
    });
    if modifiers.alt() {
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::NONE,
            timestamp: up_ts,
        });
    }
    if modifiers.control() {
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
            modifiers: Modifiers::NONE,
            timestamp: up_ts,
        });
    }
    pump_frames(harness);
}

pub(super) fn type_chars(harness: &mut Harness<Box<dyn AppHandler>>, text: &str, ts: &Cell<u64>) {
    for ch in text.chars() {
        let buf = ch.to_string();
        send_key(harness, KeyEvent::character(buf), Modifiers::NONE, ts);
    }
}

pub(super) fn wait_until(
    harness: &mut Harness<Box<dyn AppHandler>>,
    timeout: Duration,
    mut condition: impl FnMut(&Harness<Box<dyn AppHandler>>) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while !condition(harness) {
        if Instant::now() >= deadline {
            return false;
        }
        harness.advance(Duration::from_millis(30));
        harness.pump();
        std::thread::sleep(Duration::from_millis(10));
    }
    pump_frames(harness);
    true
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

pub(super) fn open_secondary_and_wait(
    harness: &mut Harness<Box<dyn AppHandler>>,
    open_fn: impl FnOnce(),
) -> Result<Arc<OffscreenSurface>> {
    let existing: HashSet<SurfaceId> = harness
        .platform()
        .offscreens()
        .iter()
        .map(|s| Surface::id(s.as_ref()))
        .collect();
    open_fn();
    ensure!(
        wait_until(harness, Duration::from_secs(3), |h| {
            h.platform()
                .offscreens()
                .iter()
                .any(|s| !existing.contains(&Surface::id(s.as_ref())))
        }),
        "secondary window surface did not open"
    );
    let surface = harness
        .platform()
        .offscreens()
        .into_iter()
        .find(|s| !existing.contains(&Surface::id(s.as_ref())))
        .context("secondary window surface missing after wait")?;
    let id = Surface::id(surface.as_ref());
    surface.set_a11y_listener(true);
    harness.deliver(id, SurfaceEvent::Focused(true));
    pump_frames(harness);
    Ok(surface)
}

pub(super) fn close_secondary(
    harness: &mut Harness<Box<dyn AppHandler>>,
    surface: &Arc<OffscreenSurface>,
) {
    let id = Surface::id(surface.as_ref());
    harness.deliver(id, SurfaceEvent::CloseRequested);
    pump_frames(harness);
    if let Some(primary) = harness.platform().offscreens().first() {
        let pid = Surface::id(primary.as_ref());
        harness.deliver(pid, SurfaceEvent::Focused(true));
        pump_frames(harness);
    }
}
