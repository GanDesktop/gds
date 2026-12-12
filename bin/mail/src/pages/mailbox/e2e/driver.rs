//! Headless `zgui` Mail workspace driver and event/clock helpers.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gds::{
    app::{Gds, ProcessResources},
    i18n::Language,
    ui::time,
};
use zgui::app::app;
use zgui::geom::{Css, CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, PointerId, PointerKind, ScrollDelta, ScrollPhase, Timestamp, WheelEvent,
};
use zgui_platform_headless::Harness;

use crate::{
    app::desktop,
    entities::workspace::display::{Display, Palette},
    features::transport::{Account, monitor::Hub},
    pages::mailbox::{Mailbox, UiState, WindowServices, window},
};

use super::a11y::SemanticStore;
use super::capture::{CaptureRegistry, CaptureState, renderer_factory, write_snapshot_files};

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
                let mail = mail_slot
                    .borrow()
                    .as_ref()
                    .copied()
                    .context("Mailbox view was not mounted")?;
                scenario(HeadlessMail {
                    harness: &mut harness,
                    mail,
                    registry: &registry_for_scenario,
                })
            })();

            if let Err(err) = result {
                *scenario_error_out.borrow_mut() = Some(err);
            }
            harness.shut_down();
            Ok(())
        })
        .map_err(|error| anyhow::anyhow!("zgui headless mail harness failed: {error}"))?;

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

pub(super) fn step_frame(harness: &mut Harness<Box<dyn AppHandler>>, millis: u64) {
    harness.advance(Duration::from_millis(millis));
    harness.pump();
}

#[allow(dead_code)]
pub(super) fn send_hover(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    ts: &Cell<u64>,
) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    harness.deliver_to_first(SurfaceEvent::Pointer {
        action: PointerAction::Moved,
        event: PointerEvent::mouse(pos),
        modifiers: Modifiers::NONE,
        timestamp: now,
    });
    pump_frames(harness);
}

pub(super) fn send_click(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    ts: &Cell<u64>,
) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    for (action, event) in [
        (PointerAction::Moved, PointerEvent::mouse(pos)),
        (
            PointerAction::Pressed,
            PointerEvent::mouse(pos).with_button(PointerButton::Primary),
        ),
        (
            PointerAction::Released,
            PointerEvent::mouse(pos).with_button(PointerButton::Primary),
        ),
    ] {
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action,
            event,
            modifiers: Modifiers::NONE,
            timestamp: now,
        });
        harness.pump();
    }
    pump_frames(harness);
}

pub(super) fn send_click_no_pump(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    ts: &Cell<u64>,
) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    for (action, event) in [
        (PointerAction::Moved, PointerEvent::mouse(pos)),
        (
            PointerAction::Pressed,
            PointerEvent::mouse(pos).with_button(PointerButton::Primary),
        ),
        (
            PointerAction::Released,
            PointerEvent::mouse(pos).with_button(PointerButton::Primary),
        ),
    ] {
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action,
            event,
            modifiers: Modifiers::NONE,
            timestamp: now,
        });
        harness.pump();
    }
}

#[allow(dead_code)]
pub(super) fn send_wheel(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    dy_lines: f32,
    ts: &Cell<u64>,
) {
    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
    ts.set(ts.get() + 16);
    harness.deliver_to_first(SurfaceEvent::Wheel {
        event: WheelEvent {
            delta: ScrollDelta::Lines {
                x: 0.0,
                y: dy_lines,
            },
            phase: ScrollPhase::Discrete,
            position: pos,
            id: PointerId::MOUSE,
            kind: PointerKind::Mouse,
        },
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
        send_key(
            harness,
            KeyEvent::character(ch.to_string()),
            Modifiers::NONE,
            ts,
        );
    }
}

pub(super) fn resize_window(harness: &mut Harness<Box<dyn AppHandler>>, width: f32, height: f32) {
    harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
        DevicePx(width),
        DevicePx(height),
    )));
    pump_frames(harness);
}

pub(super) fn wait_until(
    harness: &mut Harness<Box<dyn AppHandler>>,
    timeout: Duration,
    mut condition: impl FnMut(&Harness<Box<dyn AppHandler>>) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        harness.pump();
        if condition(harness) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(12));
        harness.advance(Duration::from_millis(16));
        harness.pump();
    }
    condition(harness)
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
