//! Shared timestamp presentation and reactive application clock for GDS.

mod clock;
mod presentation;
#[cfg(test)]
mod tests;
mod timestamp;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use zgui::reactive::{LocalStorage, Owner, RwSignal, on_cleanup_local, prelude::*};
use zgui::view::{HostHandle, TimeoutHandle, Timers, current_host};

use crate::app::{Gds, Tasks};
pub use clock::{Clock, ClockProps};
pub use presentation::{Presentation, precise};
pub use timestamp::{Timestamp, TimestampFormatter, TimestampView, TimestampViewProps};

/// How shared timestamp elements present a value.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, crate::ConfigEditor,
)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// Exact local date and time, e.g. `2026-10-25 01:54`.
    #[setting(label = "form-time-absolute")]
    Absolute,
    /// Localized distance from the current time, e.g. `3 minutes ago`.
    #[default]
    #[setting(label = "form-time-relative")]
    Relative,
}

fn next_tick_delay_now(interval_override: Option<Duration>) -> Duration {
    interval_override.unwrap_or_else(|| clock::next_tick_delay(now()))
}

struct WindowFallbackTimer {
    id: u64,
    host: HostHandle,
    refs: usize,
    alive: Rc<Cell<bool>>,
    handle: Rc<RefCell<Option<TimeoutHandle>>>,
}

/// Application-owned timestamp format and minute-aligned reactive clock state anchored to
/// [`Gds::ui`](crate::app::Gds::ui).
pub(crate) struct ClockState {
    owner: Owner,
    tasks: Tasks,
    format: RwSignal<Format, LocalStorage>,
    ticks: RwSignal<u64, LocalStorage>,
    tokio_started: Cell<bool>,
    next_fallback_id: Cell<u64>,
    fallback_timers: Rc<RefCell<Vec<WindowFallbackTimer>>>,
    #[cfg(test)]
    tick_interval_override: Cell<Option<Duration>>,
}

impl ClockState {
    pub(crate) fn new(owner: Owner, tasks: Tasks) -> Self {
        let (format, ticks) = owner.with(|| {
            (
                RwSignal::new_local(Format::default()),
                RwSignal::new_local(0_u64),
            )
        });
        let fallback_timers: Rc<RefCell<Vec<WindowFallbackTimer>>> =
            Rc::new(RefCell::new(Vec::new()));
        let timers_cleanup = Rc::clone(&fallback_timers);
        owner.with(|| {
            on_cleanup_local(move || {
                let mut drained = Vec::new();
                for entry in timers_cleanup.borrow_mut().drain(..) {
                    entry.alive.set(false);
                    if let Some(handle) = entry.handle.borrow_mut().take() {
                        drained.push(handle);
                    }
                }
                drop(drained);
            });
        });

        Self {
            owner,
            tasks,
            format,
            ticks,
            tokio_started: Cell::new(false),
            next_fallback_id: Cell::new(1),
            fallback_timers,
            #[cfg(test)]
            tick_interval_override: Cell::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_tick_interval_for_test(&self, interval: Option<Duration>) {
        self.tick_interval_override.set(interval);
    }

    fn tick_interval_override(&self) -> Option<Duration> {
        #[cfg(test)]
        {
            self.tick_interval_override.get()
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    fn start_for_current_context(&self) {
        let tick_override = self.tick_interval_override();
        if self.tasks.scope().has_runtime() {
            if self.tokio_started.replace(true) {
                return;
            }
            let (tx, rx) = tokio::sync::mpsc::channel::<()>(1);
            let ticks = self.ticks;
            self.owner.with(|| {
                let receiver = zgui::tokio::spawn_receiver(rx, move |()| {
                    let _ = ticks.try_update(|n| *n = n.wrapping_add(1));
                });
                on_cleanup_local(move || receiver.cancel());
            });
            drop(
                self.tasks
                    .scope()
                    .spawn_cancellable_named("UI relative clock", async move {
                        loop {
                            let delay = next_tick_delay_now(tick_override);
                            tokio::time::sleep(delay).await;
                            match tx.try_send(()) {
                                Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(())) => {}
                                Err(tokio::sync::mpsc::error::TrySendError::Closed(())) => break,
                            }
                        }
                    }),
            );
            return;
        }

        // Headless fallback without a Tokio runtime: schedule a per-window timer without setting
        // any global latch so closing Window 1 never freezes Window 2.
        let (Some(host), Some(timers)) = (current_host(), Timers::current()) else {
            return;
        };
        let entry_id = {
            let mut list = self.fallback_timers.borrow_mut();
            if let Some(existing) = list.iter_mut().find(|entry| entry.host.ptr_eq(&host)) {
                existing.refs += 1;
                existing.id
            } else {
                let id = self.next_fallback_id.get();
                self.next_fallback_id.set(id.saturating_add(1));
                let alive = Rc::new(Cell::new(true));
                let handle = Rc::new(RefCell::new(None));
                schedule_window_fallback(
                    timers,
                    self.ticks,
                    Rc::clone(&alive),
                    Rc::clone(&handle),
                    tick_override,
                );
                list.push(WindowFallbackTimer {
                    id,
                    host,
                    refs: 1,
                    alive,
                    handle,
                });
                id
            }
        };

        if Owner::current().is_some() {
            let fallback_timers = Rc::clone(&self.fallback_timers);
            on_cleanup_local(move || {
                let mut cancelled = None;
                let mut list = fallback_timers.borrow_mut();
                if let Some(pos) = list.iter().position(|entry| entry.id == entry_id) {
                    list[pos].refs = list[pos].refs.saturating_sub(1);
                    if list[pos].refs == 0 {
                        let removed = list.remove(pos);
                        removed.alive.set(false);
                        cancelled = removed.handle.borrow_mut().take();
                    }
                }
                drop(list);
                drop(cancelled);
            });
        }
    }
}

fn schedule_window_fallback(
    timers: Timers,
    ticks: RwSignal<u64, LocalStorage>,
    alive: Rc<Cell<bool>>,
    slot: Rc<RefCell<Option<TimeoutHandle>>>,
    interval_override: Option<Duration>,
) {
    if !alive.get() {
        return;
    }
    let delay = next_tick_delay_now(interval_override);
    let timers_next = timers.clone();
    let alive_cb = Rc::clone(&alive);
    let slot_cb = Rc::clone(&slot);
    let handle = timers.set_timeout(delay, move || {
        if !alive_cb.get() {
            return;
        }
        let _ = ticks.try_update(|n| *n = n.wrapping_add(1));
        schedule_window_fallback(timers_next, ticks, alive_cb, slot_cb, interval_override);
    });
    *slot.borrow_mut() = Some(handle);
}

#[derive(Clone)]
struct FallbackClock {
    id: u64,
    format: RwSignal<Format, LocalStorage>,
    ticks: RwSignal<u64, LocalStorage>,
    alive: Rc<Cell<bool>>,
}

thread_local! {
    static NEXT_FALLBACK_CLOCK_ID: Cell<u64> = const { Cell::new(1) };
    static FALLBACK_CLOCK: RefCell<Option<FallbackClock>> = const { RefCell::new(None) };
}

fn is_fallback_live(state: &FallbackClock) -> bool {
    state.alive.get() && state.ticks.try_get_untracked().is_some()
}

fn ensure_fallback_clock() -> FallbackClock {
    if let Some(state) = FALLBACK_CLOCK.with(|slot| {
        let current = slot.borrow();
        current.as_ref().filter(|s| is_fallback_live(s)).cloned()
    }) {
        return state;
    }

    let id = NEXT_FALLBACK_CLOCK_ID.with(|next| {
        let current = next.get();
        next.set(current.wrapping_add(1));
        current
    });
    let format = RwSignal::new_local(Format::default());
    let ticks = RwSignal::new_local(0_u64);
    let alive = Rc::new(Cell::new(true));

    if Owner::current().is_some() {
        let alive_cleanup = Rc::clone(&alive);
        on_cleanup_local(move || {
            alive_cleanup.set(false);
            FALLBACK_CLOCK.with(|slot| {
                let matches = slot.borrow().as_ref().is_some_and(|cur| cur.id == id);
                if matches {
                    *slot.borrow_mut() = None;
                }
            });
        });
    }

    let state = FallbackClock {
        id,
        format,
        ticks,
        alive,
    };
    FALLBACK_CLOCK.with(|slot| {
        *slot.borrow_mut() = Some(state.clone());
    });
    state
}

pub(crate) fn tick_signal() -> RwSignal<u64, LocalStorage> {
    if let Some(gds) = Gds::try_current() {
        let clock = gds.ui().clock();
        clock.start_for_current_context();
        return clock.ticks;
    }

    let state = ensure_fallback_clock();
    if let Some(timers) = Timers::current() {
        let alive = Rc::new(Cell::new(true));
        let slot = Rc::new(RefCell::new(None));
        schedule_window_fallback(
            timers,
            state.ticks,
            Rc::clone(&alive),
            Rc::clone(&slot),
            None,
        );
        if Owner::current().is_some() {
            on_cleanup_local(move || {
                alive.set(false);
                *slot.borrow_mut() = None;
            });
        }
    }
    state.ticks
}

/// Install or reconfigure the shared timestamp format.
pub fn apply(format: Format) {
    if let Some(gds) = Gds::try_current() {
        gds.ui().clock().format.set(format);
    } else {
        ensure_fallback_clock().format.set(format);
    }
}

/// Read the active shared timestamp format.
#[must_use]
pub fn format() -> Format {
    if let Some(gds) = Gds::try_current() {
        gds.ui().clock().format.get()
    } else {
        ensure_fallback_clock().format.get()
    }
}

/// Current wall-clock timestamp used when classifying relative times.
#[must_use]
pub fn now() -> SystemTime {
    SystemTime::now()
}
