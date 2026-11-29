use crate::app::Gds;
use crate::service::task_manager::{Scope, Supervisor};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};
use zgui::reactive::{FrameWaker, Mounted, flush, install, set_frame_waker};

#[derive(Default)]
struct NotifyWaker {
    wakes: Mutex<u64>,
    notify: Condvar,
}

impl FrameWaker for NotifyWaker {
    fn wake(&self) {
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        *wakes += 1;
        self.notify.notify_all();
    }
}

impl NotifyWaker {
    fn wait_until(&self, timeout: Duration, mut settled: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        loop {
            let seen = *self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            let outcome = flush();
            if settled() {
                return;
            }
            if outcome.needs_another_frame {
                continue;
            }
            let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            while *wakes == seen {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .expect("UI frame waker timed out waiting for supervisor task");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for supervisor task"
                );
            }
        }
    }
}

#[test]
fn inspector_disabled_unless_requested_and_quit_cancels_scope() {
    let supervisor = Supervisor::new(false).expect("start I/O supervisor");
    install().expect("install reactive runtime");
    let root = Mounted::new();
    root.with(|| {
        let gds = Gds::install(supervisor.scope());
        assert!(gds.tasks().inspector().is_none());
        assert!(!gds.tasks().is_shutting_down());
        gds.tasks().request_quit();
        assert!(gds.tasks().is_shutting_down());
        assert!(gds.tasks().scope().register().is_err());
    });
    root.unmount();
    supervisor.shutdown();
}

#[test]
fn owner_scope_cancels_subtree_when_child_owner_unmounts() {
    install().expect("install reactive runtime");
    let root = Mounted::new();
    root.with(|| {
        let gds = Gds::install(Scope::default());
        let child = Mounted::new();
        let child_scope = child.with(|| gds.tasks().owner_scope("child-view"));
        assert!(!child_scope.token().is_cancelled());
        assert!(!gds.tasks().is_shutting_down());
        child.unmount();
        assert!(child_scope.token().is_cancelled());
        assert!(!gds.tasks().is_shutting_down());
    });
    root.unmount();
}

#[test]
fn spawn_ui_delivers_supervisor_work_onto_ui_thread() {
    let supervisor = Supervisor::new(true).expect("start inspected I/O supervisor");
    install().expect("install reactive runtime");
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
    let root = Mounted::new();
    let seen = Rc::new(RefCell::new(None));
    root.with(|| {
        let gds = Gds::install(supervisor.scope());
        assert!(gds.tasks().inspector().is_some());
        let seen = Rc::clone(&seen);
        drop(
            gds.tasks()
                .spawn_ui("compute-answer", async { 21 * 2 }, move |result| {
                    *seen.borrow_mut() = Some(result.expect("task completed"));
                }),
        );
    });
    waker.wait_until(Duration::from_secs(5), || seen.borrow().is_some());
    assert_eq!(*seen.borrow(), Some(42));
    root.unmount();
    supervisor.shutdown();
}
