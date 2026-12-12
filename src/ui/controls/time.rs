//! Shared timestamp presentation and reactive application clock for GDS.

mod presentation;
#[cfg(test)]
mod tests;
mod timestamp;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, Timelike};
use serde::{Deserialize, Serialize};
use zgui::reactive::{
    LocalStorage, Owner, RwSignal, on_cleanup_local, prelude::*, provide_local_context,
    use_local_context,
};
use zgui::view::{TimeoutHandle, Timers};

use crate::app::{Gds, Tasks};
pub use presentation::{Presentation, precise};
pub use timestamp::{Timestamp, TimestampFormatter, TimestampView, TimestampViewProps};

const NANOS_PER_SECOND: u64 = 1_000_000_000;
const MINUTE_NANOS: u64 = 60 * NANOS_PER_SECOND;
const MIN_TICK_DELAY: Duration = Duration::from_millis(50);

/// Remaining duration until the start of the next whole local minute.
fn next_tick_delay(now: SystemTime) -> Duration {
    let local: DateTime<Local> = now.into();
    let elapsed_nanos = u64::from(local.second().min(59)) * NANOS_PER_SECOND
        + u64::from(local.nanosecond().min(999_999_999));
    let remaining_nanos = MINUTE_NANOS.saturating_sub(elapsed_nanos);
    Duration::from_nanos(remaining_nanos).max(MIN_TICK_DELAY)
}

/// How shared timestamp elements present a value.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// Exact local date and time, e.g. `2026-10-25 01:54`.
    Absolute,
    /// Localized distance from the current time, e.g. `3 minutes ago`.
    #[default]
    Relative,
}

fn next_tick_delay_now(interval_override: Option<Duration>) -> Duration {
    interval_override.unwrap_or_else(|| next_tick_delay(now()))
}

/// Application-owned timestamp format and minute-aligned reactive clock state anchored to
/// [`Gds::ui`](crate::app::Gds::ui).
pub(crate) struct ClockState {
    owner: Owner,
    tasks: Tasks,
    format: RwSignal<Format, LocalStorage>,
    ticks: RwSignal<u64, LocalStorage>,
    tokio_started: Cell<bool>,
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
        Self {
            owner,
            tasks,
            format,
            ticks,
            tokio_started: Cell::new(false),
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

    fn start(&self) {
        let tick_override = self.tick_interval_override();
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
    }
}

struct WindowClock {
    ticks: RwSignal<u64, LocalStorage>,
    timeout: RefCell<Option<TimeoutHandle>>,
    subscribers: Cell<usize>,
}

impl Default for WindowClock {
    fn default() -> Self {
        Self {
            ticks: RwSignal::new_local(0),
            timeout: RefCell::default(),
            subscribers: Cell::new(0),
        }
    }
}

impl WindowClock {
    fn subscribe(self: &Rc<Self>, timers: Timers) {
        let count = self.subscribers.get();
        self.subscribers.set(count + 1);
        if count == 0 {
            self.schedule(timers);
        }
        let clock = Rc::downgrade(self);
        on_cleanup_local(move || {
            if let Some(clock) = clock.upgrade() {
                let remaining = clock.subscribers.get() - 1;
                clock.subscribers.set(remaining);
                if remaining == 0 {
                    clock.timeout.take();
                }
            }
        });
    }

    fn schedule(self: &Rc<Self>, timers: Timers) {
        let clock = Rc::downgrade(self);
        let next = timers.clone();
        let handle = timers.set_timeout(next_tick_delay_now(None), move || {
            if let Some(clock) = clock.upgrade() {
                clock.ticks.update(|n| *n = n.wrapping_add(1));
                if clock.subscribers.get() > 0 {
                    clock.schedule(next);
                }
            }
        });
        self.timeout.replace(Some(handle));
    }
}

pub(crate) fn tick_signal() -> RwSignal<u64, LocalStorage> {
    if let Some(gds) = Gds::try_current()
        && gds.tasks().scope().has_runtime()
    {
        let clock = gds.ui().clock();
        clock.start();
        return clock.ticks;
    }

    let clock = crate::app::ui::host::state::<Rc<WindowClock>>()
        .expect("a clock component has a reactive owner");
    if let Some(timers) = Timers::current() {
        clock.subscribe(timers);
    }
    clock.ticks
}

// A standalone caller may configure a default before any reactive tree exists.
// Only the plain setting lives here. Reactive values belong to their tree.
thread_local! {
    static INITIAL_FORMAT: Cell<Format> = const { Cell::new(Format::Relative) };
}

#[derive(Clone, Copy)]
struct StandaloneFormat(RwSignal<Format, LocalStorage>);

fn standalone_format() -> Option<RwSignal<Format, LocalStorage>> {
    let mut root = Owner::current()?;
    if let Some(setting) = use_local_context::<StandaloneFormat>()
        && !setting.0.is_disposed()
    {
        return Some(setting.0);
    }
    while let Some(parent) = root.parent() {
        root = parent;
    }
    Some(root.with(|| {
        let value = RwSignal::new_local(INITIAL_FORMAT.get());
        provide_local_context(StandaloneFormat(value));
        value
    }))
}

/// Install or reconfigure the shared timestamp format.
pub fn apply(format: Format) {
    if let Some(gds) = Gds::try_current() {
        gds.ui().clock().format.set(format);
    } else if let Some(setting) = standalone_format() {
        setting.set(format);
    } else {
        INITIAL_FORMAT.set(format);
    }
}

/// Read the active shared timestamp format.
#[must_use]
pub fn format() -> Format {
    if let Some(gds) = Gds::try_current() {
        gds.ui().clock().format.get()
    } else {
        standalone_format().map_or_else(|| INITIAL_FORMAT.get(), |s| s.get())
    }
}

/// Current wall-clock timestamp used when classifying relative times.
#[must_use]
pub fn now() -> SystemTime {
    SystemTime::now()
}
