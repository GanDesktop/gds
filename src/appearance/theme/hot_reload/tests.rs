use super::HotReload;
use crate::app::Gds;
use crate::appearance::DesktopAppearance;
use crate::appearance::theme::{Appearance, ModePreference, Prepared, Source};
use crate::service::task_manager::Supervisor;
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
                    .expect("UI frame waker timed out waiting for hot-reload event");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for hot-reload event"
                );
            }
        }
    }
}

#[test]
fn dropping_hot_reload_breaks_cycle_and_stops_watcher_before_owner_unmount() {
    let supervisor = Supervisor::new(true).expect("start inspected supervisor");
    install().expect("install reactive runtime");
    let root = Mounted::new();
    root.with(|| {
        let _gds = Gds::install(supervisor.scope());
        let child = supervisor.scope().named_child("hot-reload-drop-test");
        let reload_scope = (*child).clone();
        let reload = HotReload::new(
            Appearance {
                source: Source::Builtin,
                mode: ModePreference::Dark,
                ..Appearance::default()
            },
            DesktopAppearance::default(),
            child,
            |_| Ok(()),
        );
        let weak = Rc::downgrade(&reload.state);
        assert!(weak.upgrade().is_some());
        assert!(!reload_scope.token().is_cancelled());
        assert!(
            supervisor
                .scope()
                .snapshot()
                .tasks
                .iter()
                .any(|task| task.name == "Watch appearance files")
        );

        drop(reload);

        assert!(
            weak.upgrade().is_none(),
            "HotReload must not retain an Rc cycle through spawn_receiver"
        );
        assert!(
            reload_scope.token().is_cancelled(),
            "dropping HotReload must cancel its task scope immediately"
        );
        supervisor
            .scope()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), reload_scope.shutdown())
                    .await
                    .expect("watcher task should stop promptly after Drop")
            })
            .expect("supervisor block_on");
        assert!(
            !supervisor
                .scope()
                .snapshot()
                .tasks
                .iter()
                .any(|task| task.name == "Watch appearance files")
        );
    });
    root.unmount();
    supervisor.shutdown();
}

#[test]
fn in_flight_reload_preserves_newer_opacity_and_rounded_corner_edits() {
    let supervisor = Supervisor::new(false).expect("start supervisor");
    install().expect("install reactive runtime");
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
    let root = Mounted::new();
    let installed: Rc<RefCell<Option<Prepared>>> = Rc::new(RefCell::new(None));
    let reload = root.with(|| {
        let _gds = Gds::install(supervisor.scope());
        let child = supervisor.scope().named_child("hot-reload-sync-test");
        let installed_slot = Rc::clone(&installed);
        let reload = HotReload::new(
            Appearance {
                source: Source::Builtin,
                mode: ModePreference::Light,
                content_opacity: 1.0,
                sidebar_opacity: 1.0,
                rounded_corners: false,
                ..Appearance::default()
            },
            DesktopAppearance::default(),
            child,
            move |prepared| {
                *installed_slot.borrow_mut() = Some(prepared);
                Ok(())
            },
        );
        reload.refresh();
        // Mutate live surface preferences before the UI thread drains the in-flight reload.
        reload.sync_opacity(0.65, 0.55);
        reload.sync_rounded_corners(true);
        reload
    });

    waker.wait_until(Duration::from_secs(5), || installed.borrow().is_some());

    let prepared = installed.borrow().clone().expect("installed reload");
    assert!((prepared.appearance().content_opacity - 0.65).abs() < 1e-4);
    assert!((prepared.appearance().sidebar_opacity - 0.55).abs() < 1e-4);
    assert!(prepared.appearance().rounded_corners);

    drop(reload);
    root.unmount();
    supervisor.shutdown();
}
