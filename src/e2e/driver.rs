//! Generic headless `zgui` event delivery, clock stepping, window lifecycle, and synchronization
//! helpers shared across application E2E suites.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use zgui::app::Handler;
use zgui::geom::{Css, CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent, SurfaceId};
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, PointerId, PointerKind, ScrollDelta, ScrollPhase, Timestamp, WheelEvent,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::a11y::SemanticStore;
use super::capture::{CaptureState, write_snapshot_files};

/// Drives a built headless `zgui::app::Handler`, enabling accessibility tracking and initial focus,
/// pumping initial frames, executing `scenario`, and cleanly shutting down the harness.
///
/// # Errors
/// Returns an error if the headless platform driver fails (prefixed with `harness_error`) or if
/// `scenario` returns an error.
pub fn drive_headless(
    handler: Handler,
    harness_error: &'static str,
    scenario: impl FnOnce(&mut Harness<Box<dyn AppHandler>>) -> Result<()>,
) -> Result<()> {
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

            if let Err(err) = scenario(&mut harness) {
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

/// Advances the headless harness clock and pumps events across 8 settled frames.
pub fn pump_frames(harness: &mut Harness<Box<dyn AppHandler>>) {
    for _ in 0..8 {
        harness.pump();
        harness.advance(Duration::from_millis(30));
        harness.pump();
    }
}

/// Advances the headless harness clock by `millis` and pumps one frame.
pub fn step_frame(harness: &mut Harness<Box<dyn AppHandler>>, millis: u64) {
    harness.advance(Duration::from_millis(millis));
    harness.pump();
}

/// Delivers a mouse move event to the primary surface and settles frames.
pub fn send_hover(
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

/// Delivers a pointer move, press, and release to the primary surface without trailing settle
/// frames, allowing callers to sample intermediate animation states frame by frame.
pub fn send_click_no_pump(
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
}

/// Delivers a click on the primary surface with `Modifiers::NONE` and settles frames.
pub fn send_click(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    button: PointerButton,
    ts: &Cell<u64>,
) {
    send_click_with_modifiers(harness, pos, button, Modifiers::NONE, ts);
}

/// Delivers a click on the primary surface with `modifiers` and settles frames.
pub fn send_click_with_modifiers(
    harness: &mut Harness<Box<dyn AppHandler>>,
    pos: Point<CssPx, Css>,
    button: PointerButton,
    modifiers: Modifiers,
    ts: &Cell<u64>,
) {
    send_click_no_pump(harness, pos, button, modifiers, ts);
    pump_frames(harness);
}

/// Delivers a click to a specific headless `surface` and settles frames.
pub fn send_click_on(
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

/// Delivers a discrete vertical mouse wheel event at `pos` on the primary surface and settles
/// frames.
pub fn send_wheel(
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

/// Delivers a key press/release pair (plus synthetic Alt/Control releases when held) and settles
/// frames.
pub fn send_key(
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

/// Types every character of `text` as individual key events with `Modifiers::NONE`.
pub fn type_chars(harness: &mut Harness<Box<dyn AppHandler>>, text: &str, ts: &Cell<u64>) {
    for ch in text.chars() {
        send_key(
            harness,
            KeyEvent::character(ch.to_string()),
            Modifiers::NONE,
            ts,
        );
    }
}

/// Resizes the primary headless surface to `width` x `height` device pixels and settles frames.
pub fn resize_window(harness: &mut Harness<Box<dyn AppHandler>>, width: f32, height: f32) {
    harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
        DevicePx(width),
        DevicePx(height),
    )));
    pump_frames(harness);
}

/// Pumps the harness until `condition` returns `true` or `timeout` elapses, returning immediately
/// once `condition` is satisfied.
pub fn wait_until(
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
        std::thread::sleep(Duration::from_millis(10));
        harness.advance(Duration::from_millis(20));
        harness.pump();
    }
    condition(harness)
}

/// Pumps the harness until `condition` returns `true` or `timeout` elapses, then settles frames
/// with [`pump_frames`] before returning `true`.
pub fn wait_until_settled(
    harness: &mut Harness<Box<dyn AppHandler>>,
    timeout: Duration,
    condition: impl FnMut(&Harness<Box<dyn AppHandler>>) -> bool,
) -> bool {
    if wait_until(harness, timeout, condition) {
        pump_frames(harness);
        true
    } else {
        false
    }
}

/// Settles frames, ingests the latest accessibility tree, and persists `{name}.accessibility.txt`
/// and `{name}.png` under `artifacts`.
///
/// # Errors
/// Returns an error if no frame was rendered, the rendered frame is uniform solid color, or
/// writing either artifact fails.
pub fn capture_checkpoint(
    name: &str,
    harness: &mut Harness<Box<dyn AppHandler>>,
    semantic: &mut SemanticStore,
    capture: &Rc<RefCell<CaptureState>>,
    artifacts: &Path,
) -> Result<()> {
    pump_frames(harness);
    semantic.ingest_from(harness);
    write_snapshot_files(name, semantic, capture, artifacts)
}

/// Triggers `open_fn` to open a secondary window, waits for the new headless surface to appear,
/// enables its accessibility listener, focuses it, and settles frames.
///
/// # Errors
/// Returns an error if no new secondary surface appears within the wait timeout.
pub fn open_secondary_and_wait(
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
        wait_until_settled(harness, Duration::from_secs(3), |h| {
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

/// Requests closure of a secondary offscreen `surface` and restores focus to the primary surface.
pub fn close_secondary(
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
