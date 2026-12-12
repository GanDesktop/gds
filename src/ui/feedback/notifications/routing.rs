use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, StoredValue, on_cleanup_local};
use zgui::runtime::{WindowHandle, WindowId, try_use_window};

use super::{NotificationQueue, Report};

/// Application-wide reports wait here until a notification host holds keyboard focus.
#[derive(Clone)]
pub struct Notifications(StoredValue<Rc<Routing>, LocalStorage>);

#[derive(Default)]
struct Routing {
    hosts: RefCell<HashMap<WindowId, NotificationQueue>>,
    focused: Cell<Option<WindowId>>,
    pending: RefCell<Vec<Report>>,
}

pub(crate) enum Destination {
    Window(Option<NotificationQueue>),
    Application(Notifications),
}

impl Destination {
    pub(crate) fn report(&self, report: Report) {
        match self {
            Self::Window(queue) => {
                report.trace();
                if let Some(queue) = queue.filter(|q| q.is_alive()) {
                    queue.push(report);
                }
            }
            Self::Application(app) => app.report(report),
        }
    }
}

impl Notifications {
    pub(crate) fn new() -> Self {
        Self(StoredValue::new_local(Rc::default()))
    }

    /// Deliver an application report to the foreground notification host, or queue it until focus.
    pub fn report(&self, report: Report) {
        report.trace();
        let Some(routing) = self.0.try_get_value() else {
            return;
        };
        if let Some(queue) = routing.focused.get().and_then(|id| routing.queue(id)) {
            queue.push(report);
        } else {
            routing.pending.borrow_mut().push(report);
        }
    }

    /// Deliver a window-specific report while its notification host is mounted.
    pub fn report_in(&self, window: &WindowHandle, report: Report) {
        Destination::Window(self.queue(window.id())).report(report);
    }

    #[cfg(test)]
    pub(crate) fn pending_summaries(&self) -> Vec<String> {
        self.0
            .try_with_value(|r| {
                r.pending
                    .borrow()
                    .iter()
                    .map(|report| report.summary.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn queue(&self, id: WindowId) -> Option<NotificationQueue> {
        self.0.try_with_value(|r| r.queue(id)).flatten()
    }

    pub(super) fn current_queue(&self) -> Option<NotificationQueue> {
        try_use_window().and_then(|w| self.queue(w.id()))
    }

    pub(crate) fn destination(&self) -> Destination {
        if let Some(local) = NotificationQueue::local() {
            return Destination::Window(Some(local));
        }
        match try_use_window() {
            Some(window) => Destination::Window(self.queue(window.id())),
            None => Destination::Application(self.clone()),
        }
    }

    pub(super) fn register(&self, window: WindowHandle, queue: NotificationQueue) {
        let id = window.id();
        let Some(routing) = self.0.try_get_value() else {
            return;
        };
        routing.hosts.borrow_mut().insert(id, queue);
        let listener = self.clone();
        let guard = window.on_focus_change(move |focused| {
            if let Some(routing) = listener.0.try_get_value() {
                routing.focus_changed(id, queue, focused);
            }
        });
        routing.focus_changed(id, queue, window.focused().get_untracked());
        let app = self.clone();
        on_cleanup_local(move || {
            drop(guard);
            if let Some(routing) = app.0.try_get_value()
                && routing.is_registered(id, queue)
            {
                routing.hosts.borrow_mut().remove(&id);
                if routing.focused.get() == Some(id) {
                    routing.focused.set(None);
                }
            }
        });
    }
}

impl Routing {
    fn queue(&self, id: WindowId) -> Option<NotificationQueue> {
        self.hosts
            .borrow()
            .get(&id)
            .copied()
            .filter(|q| q.is_alive())
    }

    fn is_registered(&self, id: WindowId, queue: NotificationQueue) -> bool {
        // Each host owns its entries signal. An outgoing host can unmount after its replacement.
        self.hosts
            .borrow()
            .get(&id)
            .is_some_and(|q| q.entries == queue.entries)
    }

    fn focus_changed(&self, id: WindowId, queue: NotificationQueue, focused: bool) {
        if !self.is_registered(id, queue) {
            return;
        }
        if focused {
            self.focused.set(Some(id));
            let pending = self.pending.take();
            for report in pending {
                queue.push(report);
            }
        } else if self.focused.get() == Some(id) {
            self.focused.set(None);
        }
    }
}
