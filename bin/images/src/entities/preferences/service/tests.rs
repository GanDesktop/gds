use std::{
    path::PathBuf,
    sync::{Condvar, PoisonError},
    time::{Duration, Instant},
};

use gds::{appearance::theme, service::task_manager::Supervisor};
use zgui::reactive::{FrameWaker, Mounted, flush, install, set_frame_waker};

use super::*;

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
                    .expect("UI frame waker timed out waiting for preferences task");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for preferences task"
                );
            }
        }
    }
}

struct Harness {
    root: Option<Mounted>,
    service: Service,
    supervisor: Supervisor,
    waker: Arc<NotifyWaker>,
}

impl Harness {
    fn new(path: PathBuf) -> Self {
        let _ = install();
        let waker = Arc::new(NotifyWaker::default());
        set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
        let supervisor = Supervisor::new(false).expect("preference test runtime");
        let scope = supervisor.scope();
        let root = Mounted::new();
        let service = root.with(|| {
            let app = Gds::install(scope.clone());
            let mut startup = api::read_startup_from(path);
            startup.preferences.appearance.source = theme::Source::Builtin;
            app.appearance()
                .theme()
                .apply(&startup.preferences.appearance)
                .expect("initial theme");
            app.appearance()
                .theme()
                .configure_hot_reload(startup.preferences.appearance.clone());
            Service::install(startup, &scope)
        });
        Self {
            root: Some(root),
            service,
            supervisor,
            waker,
        }
    }

    fn with<R>(&self, run: impl FnOnce(&Service) -> R) -> R {
        self.root
            .as_ref()
            .expect("mounted harness")
            .with(|| Gds::current().with(|| run(&self.service)))
    }

    fn shutdown(&self) {
        self.supervisor.shutdown();
        for _ in 0..4 {
            flush();
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(root) = self.root.take() {
            root.unmount();
        }
    }
}

#[test]
fn concurrent_theme_opacity_corners_and_font_edits_do_not_cancel_or_overwrite_each_other() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");
    let harness = Harness::new(path.clone());
    let waker = Arc::clone(&harness.waker);

    harness.with(|service| {
        assert!(Service::try_current().is_some());
        service
            .edit(|preferences| {
                preferences.appearance.mode = theme::ModePreference::Light;
            })
            .expect("theme edit accepted");
        service
            .edit(|preferences| {
                preferences.appearance.content_opacity = 0.72;
                preferences.appearance.sidebar_opacity = 0.64;
                preferences.appearance.rounded_corners = true;
            })
            .expect("synchronous opacity and corner edits accepted");
        service
            .edit(|preferences| {
                preferences.font.size = 17.0;
            })
            .expect("font edit accepted without cancelling theme preparation");

        let immediate = service.snapshot();
        assert!((immediate.appearance.content_opacity - 0.72).abs() <= f32::EPSILON);
        assert!((immediate.appearance.sidebar_opacity - 0.64).abs() <= f32::EPSILON);
        assert!(immediate.appearance.rounded_corners);

        waker.wait_until(Duration::from_secs(5), || {
            service.snapshot().appearance.mode == theme::ModePreference::Light
                && (service.snapshot().font.size - 17.0).abs() <= f32::EPSILON
        });

        let final_snapshot = service.snapshot();
        assert_eq!(final_snapshot.appearance.mode, theme::ModePreference::Light);
        assert!((final_snapshot.appearance.content_opacity - 0.72).abs() <= f32::EPSILON);
        assert!((final_snapshot.appearance.sidebar_opacity - 0.64).abs() <= f32::EPSILON);
        assert!(final_snapshot.appearance.rounded_corners);
        assert!((final_snapshot.font.size - 17.0).abs() <= f32::EPSILON);

        let gds = Gds::current();
        let live_theme = gds.appearance().theme();
        assert_eq!(live_theme.mode_untracked(), theme::Mode::Light);
        let live_appearance = live_theme.prepared().get_untracked();
        assert!((live_appearance.appearance().content_opacity - 0.72).abs() <= f32::EPSILON);
        assert!((live_appearance.appearance().sidebar_opacity - 0.64).abs() <= f32::EPSILON);
        assert!(live_theme.rounded_corners());
        assert!((gds.appearance().typography().size_untracked() - 17.0).abs() <= f32::EPSILON);
        assert_eq!(service.error().get_untracked(), None);
    });

    harness.shutdown();
    let saved: Preferences =
        toml::from_str(&std::fs::read_to_string(&path).expect("saved preferences"))
            .expect("valid saved preferences");
    assert_eq!(saved.appearance.mode, theme::ModePreference::Light);
    assert!((saved.appearance.content_opacity - 0.72).abs() <= f32::EPSILON);
    assert!((saved.appearance.sidebar_opacity - 0.64).abs() <= f32::EPSILON);
    assert!(saved.appearance.rounded_corners);
    assert!((saved.font.size - 17.0).abs() <= f32::EPSILON);
}

#[test]
fn invalid_font_rejects_update_before_changing_live_theme() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");
    let harness = Harness::new(path.clone());
    harness.with(|service| {
        let previous = service.snapshot();
        let palette = Gds::current().appearance().theme().colors();
        let mut invalid = previous.clone();
        invalid.appearance.mode = theme::ModePreference::Light;
        invalid.font.size = f32::NAN;
        assert!(service.update(invalid).is_err());
        assert_eq!(service.snapshot(), previous);
        assert_eq!(Gds::current().appearance().theme().colors(), palette);
    });
    harness.shutdown();
    assert!(!path.exists());
}
