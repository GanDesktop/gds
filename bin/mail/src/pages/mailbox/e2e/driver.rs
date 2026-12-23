//! Headless `zgui` Mail workspace driver, delegating generic event/clock helpers to
//! `gds::e2e::driver`.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result};
use gds::{
    app::{Gds, ProcessResources},
    i18n::Language,
    ui::time,
};
use zgui::app::app;
use zgui::geom::{Css, CssPx, Point};
use zgui::platform::AppHandler;
use zgui::vocab::{Modifiers, PointerButton};
use zgui_platform_headless::Harness;

use crate::{
    app::desktop,
    entities::workspace::display::{Display, Palette},
    features::transport::{Account, monitor::Hub},
    pages::mailbox::{Mailbox, UiState, WindowServices, window},
};

use super::a11y::SemanticStore;
use super::capture::{CaptureRegistry, CaptureState, renderer_factory, write_snapshot_files};

pub(super) use gds::e2e::driver::{
    pump_frames, resize_window, send_hover, send_key, send_wheel, step_frame, type_chars,
    wait_until,
};

pub(super) const WIDE_WIDTH: f32 = 1280.0;
pub(super) const WIDE_HEIGHT: f32 = 820.0;
pub(super) const COMPACT_WIDTH: f32 = 900.0;
pub(super) const COMPACT_HEIGHT: f32 = 700.0;
pub(super) const MICRO_WIDTH: f32 = 560.0;
pub(super) const MICRO_HEIGHT: f32 = 660.0;

pub(super) struct MailLaunch {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) language: Language,
    pub(super) palette: Palette,
    pub(super) animations_enabled: bool,
    pub(super) account: Account,
}

pub(super) struct HeadlessMail<'a> {
    pub(super) harness: &'a mut Harness<Box<dyn AppHandler>>,
    pub(super) mail: Mailbox,
    pub(super) registry: &'a CaptureRegistry,
}

pub(super) fn run_headless_mail(
    launch: MailLaunch,
    common: &Rc<ProcessResources>,
    hub: Arc<Hub>,
    scenario: impl FnOnce(HeadlessMail<'_>) -> Result<()>,
) -> Result<()> {
    let MailLaunch {
        width,
        height,
        language,
        palette,
        animations_enabled,
        account,
    } = launch;

    let display = Display {
        language: Some(language),
        palette,
        animations_enabled: Some(animations_enabled),
        ..Display::default()
    };
    let catalog = crate::shared::i18n::catalog(language)?;
    let title = catalog.text("mail-title").unwrap_or("GDS Mail").to_owned();

    let registry = CaptureRegistry::default();
    let registry_for_scenario = registry.clone();
    let mail_slot: Rc<RefCell<Option<Mailbox>>> = Rc::new(RefCell::new(None));
    let mail_for_view = Rc::clone(&mail_slot);
    let ui_slot: Rc<RefCell<Option<UiState>>> = Rc::new(RefCell::new(None));
    let ui_for_view = Rc::clone(&ui_slot);
    let common_for_ctx = Rc::clone(common);
    let theme_prefs = display.theme();
    let font_prefs = display.font();
    let dates = display.dates;

    let handler = app()
        .with_title(title)
        .with_application_id(desktop::ID)
        .with_size(width, height)
        .with_renderer(renderer_factory(registry))
        .with_context(move || {
            let gds = common_for_ctx.install_gds();
            gds.appearance().motion().set_enabled(animations_enabled);
            let _ = gds.appearance().theme().apply(&theme_prefs);
            let _ = gds.appearance().typography().apply(&font_prefs);
            gds.i18n().install_catalog(catalog);
            time::apply(dates);
            *ui_slot.borrow_mut() = Some(UiState::new(&gds, display));
        })
        .into_handler(move || {
            let _ = Gds::current().appearance().install_window_sheet();
            let ui = ui_for_view
                .borrow()
                .expect("UiState installed in context hook");
            let services = WindowServices::new(ui, hub.clone());
            let slot = Rc::clone(&mail_for_view);
            window::headless_inbox(
                true,
                account.clone(),
                services,
                Rc::new(move |mailbox| {
                    *slot.borrow_mut() = Some(mailbox);
                }),
            )
        })
        .context("build headless GDS Mail application")?;

    gds::e2e::driver::drive_headless(
        handler,
        "zgui headless mail harness failed",
        move |harness| {
            let mail = mail_slot
                .borrow()
                .as_ref()
                .copied()
                .context("Mailbox view was not mounted")?;
            scenario(HeadlessMail {
                harness,
                mail,
                registry: &registry_for_scenario,
            })
        },
    )
}

pub(super) fn send_click(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    ts: &Cell<u64>,
) {
    gds::e2e::driver::send_click(harness, pos, PointerButton::Primary, ts);
}

pub(super) fn send_click_no_pump(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    ts: &Cell<u64>,
) {
    gds::e2e::driver::send_click_no_pump(harness, pos, PointerButton::Primary, Modifiers::NONE, ts);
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
    write_snapshot_files(name, semantic, capture, artifacts)?;
    eprintln!(
        "[mail-e2e] checkpoint {name} ({}, frames={})",
        capture.borrow().backend_label(),
        capture.borrow().frames()
    );
    Ok(())
}
