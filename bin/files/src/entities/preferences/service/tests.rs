use std::{
    path::PathBuf,
    sync::{
        Condvar, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gds::{appearance::theme, service::task_manager::Supervisor};
use zgui::reactive::{
    FrameWaker, Mounted, RenderEffect, flush, install, on_cleanup_local, set_frame_waker,
};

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
            let mut preferences = Preferences::default();
            preferences.appearance.source = theme::Source::Builtin;
            app.appearance()
                .theme()
                .apply(&preferences.appearance)
                .expect("initial theme");
            app.appearance()
                .theme()
                .configure_hot_reload(preferences.appearance.clone());
            Service::new(preferences, path, &scope)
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
fn independent_edits_are_preserved_and_exit_drains_the_latest_snapshot() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");
    let harness = Harness::new(path.clone());
    let expected = harness.with(|service| {
        service
            .edit(|preferences| preferences.files.show_hidden = true)
            .expect("first window change");
        service
            .edit(|preferences| preferences.files.sidebar.tabs_height = Some(240.0))
            .expect("second window change");
        let expected = service.snapshot();
        assert!(expected.files.show_hidden);
        assert_eq!(expected.files.sidebar.tabs_height, Some(240.0));
        expected
    });
    harness.shutdown();
    let saved: Preferences =
        toml::from_str(&std::fs::read_to_string(path).expect("saved preferences"))
            .expect("valid preferences");
    assert_eq!(saved, expected);
    harness.with(|service| {
        assert!(
            service
                .edit(|preferences| preferences.files.show_hidden = false)
                .is_err()
        );
        assert_eq!(service.snapshot(), expected);
    });
}

#[test]
fn failed_persistence_reports_an_error_and_keeps_the_live_snapshot() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let parent = directory.path().join("not-a-directory");
    std::fs::write(&parent, "keep this file").expect("blocked destination");
    let harness = Harness::new(parent.join("settings.toml"));
    let reported = Arc::new(AtomicBool::new(false));
    let notification = reported.clone();
    harness.with(|service| {
        let error = service.error();
        let fx = RenderEffect::new(move |_| {
            if error.get().is_some() {
                notification.store(true, Ordering::SeqCst);
            }
        });
        on_cleanup_local(move || drop(fx));
        service
            .edit(|preferences| preferences.files.show_hidden = true)
            .expect("live change accepted");
        assert!(service.snapshot().files.show_hidden);
    });
    harness.shutdown();
    assert!(reported.load(Ordering::SeqCst));
    assert!(harness.with(|service| service.snapshot().files.show_hidden));
    assert_eq!(
        std::fs::read_to_string(parent).expect("original file"),
        "keep this file"
    );
}

#[test]
fn invalid_font_rejects_the_entire_update_before_changing_the_theme() {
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

#[test]
fn external_config_edit_does_not_block_persisting_sidebar_show_volumes() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");

    let mut initial = Preferences::default();
    initial.appearance.source = theme::Source::Builtin;
    std::fs::write(
        &path,
        toml::to_string_pretty(&initial).expect("serialize initial preferences"),
    )
    .expect("seed settings.toml");

    let harness = Harness::new(path.clone());

    // Another process (for example a portal file picker) writes settings.toml externally.
    let mut external = initial;
    external.files.show_hidden = true;
    std::fs::write(
        &path,
        toml::to_string_pretty(&external).expect("serialize external preferences"),
    )
    .expect("simulate external writer");

    harness.with(|service| {
        service
            .edit(|preferences| preferences.files.sidebar.show_volumes = true)
            .expect("toggle show_volumes");
        service
            .edit(|preferences| preferences.files.auto_focus_search = true)
            .expect("follow-up edit");
    });
    harness.shutdown();

    assert_eq!(
        harness.with(|service| service.error().get_untracked()),
        None
    );
    let saved: Preferences =
        toml::from_str(&std::fs::read_to_string(&path).expect("read saved settings"))
            .expect("valid saved settings");
    assert!(saved.files.sidebar.show_volumes);
    assert!(saved.files.auto_focus_search);
    assert!(saved.files.show_hidden);
}

#[test]
fn corrupt_startup_config_reports_save_error_without_overwriting_disk() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");
    let corrupt = "[files.sidebar]\nshow_volumes = [broken\n";
    std::fs::write(&path, corrupt).expect("seed corrupt config");

    let mut startup = api::read_startup_from(path.clone());
    assert!(startup.notice.is_some());
    startup.preferences.appearance.source = theme::Source::Builtin;
    let _ = install();
    let supervisor = Supervisor::new(false).expect("preference test runtime");
    let scope = supervisor.scope();
    let root = Mounted::new();
    let service = root.with(|| {
        let app = Gds::install(scope.clone());
        app.appearance()
            .theme()
            .apply(&startup.preferences.appearance)
            .expect("initial theme");
        app.appearance()
            .theme()
            .configure_hot_reload(startup.preferences.appearance.clone());
        Service::install_loaded(startup, &scope)
    });

    root.with(|| {
        Gds::current().with(|| {
            service
                .edit(|preferences| preferences.files.sidebar.show_volumes = true)
                .expect("accept edit while disk is corrupt");
        });
    });

    supervisor.shutdown();
    for _ in 0..4 {
        flush();
    }

    let error = root.with(|| Gds::current().with(|| service.error().get_untracked()));
    assert!(
        error
            .as_deref()
            .is_some_and(|message| message.contains("invalid configuration")),
        "expected parse error on corrupt startup config, got {error:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("corrupt config remains intact"),
        corrupt
    );
    root.unmount();
}

#[test]
fn install_uses_isolated_temp_path_and_persists_without_error() {
    let root_dir = tempfile::tempdir().expect("fixture directory");
    let mut isolated = tempfile::tempdir_in(root_dir.path()).expect("isolated settings directory");
    // The outer fixture cleans up after we read the drained writer's output.
    isolated.disable_cleanup(true);
    let settings = isolated.path().join("settings.toml");

    let _ = install();
    let supervisor = Supervisor::new(false).expect("preference test runtime");
    let scope = supervisor.scope();
    let root = Mounted::new();
    let service = root.with(|| {
        let app = Gds::install(scope.clone());
        let mut preferences = Preferences::default();
        preferences.appearance.source = theme::Source::Builtin;
        app.appearance()
            .theme()
            .apply(&preferences.appearance)
            .expect("initial theme");
        app.appearance()
            .theme()
            .configure_hot_reload(preferences.appearance.clone());
        Service::install_in(preferences, &scope, isolated)
    });

    root.with(|| {
        Gds::current().with(|| {
            service
                .edit(|preferences| {
                    preferences.thumbnailers.enabled = false;
                    preferences.files.show_hidden = true;
                })
                .expect("accept isolated edits");
        });
    });

    supervisor.shutdown();
    let saved: Preferences =
        toml::from_str(&std::fs::read_to_string(settings).expect("read isolated settings"))
            .expect("parse isolated settings");
    assert!(!saved.thumbnailers.enabled);
    assert!(saved.files.show_hidden);
    assert!(Service::current().snapshot().files.show_hidden);
    root.unmount();
    assert!(Service::try_current().is_none());

    let next_supervisor = Supervisor::new(false).expect("restart preferences runtime");
    let next_root = Mounted::new();
    next_root.with(|| {
        let scope = next_supervisor.scope();
        Gds::install(scope.clone());
        Service::install(Preferences::default(), &scope).expect("install new preferences")
    });
    assert!(matches!(
        service.edit(|prefs| prefs.files.show_hidden = true),
        Err(Error::Closed)
    ));
    assert!(!Service::current().snapshot().files.show_hidden);
    next_root.unmount();
    next_supervisor.shutdown();
}

#[test]
fn async_appearance_and_font_preparation_preserves_concurrent_edits_and_supersedes_stale_requests()
{
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");
    let harness = Harness::new(path.clone());
    let waker = Arc::clone(&harness.waker);

    harness.with(|service| {
        // Trigger an async appearance + font change, then immediately supersede with Light + 16px,
        // and concurrently toggle show_hidden before the blocking prepare completes.
        service
            .edit(|preferences| {
                preferences.appearance.source =
                    theme::Source::Custom(PathBuf::from("nonexistent-theme.toml"));
            })
            .expect("first async appearance request accepted");
        service
            .edit(|preferences| {
                preferences.appearance.source = theme::Source::Builtin;
                preferences.appearance.mode = theme::ModePreference::Light;
                preferences.font.size = 16.0;
            })
            .expect("superseding async appearance + font request accepted");
        service
            .edit(|preferences| {
                preferences.files.show_hidden = true;
            })
            .expect("concurrent non-appearance edit accepted immediately");
        assert!(service.snapshot().files.show_hidden);

        waker.wait_until(Duration::from_secs(5), || {
            service.snapshot().appearance.mode == theme::ModePreference::Light
                && (service.snapshot().font.size - 16.0).abs() <= f32::EPSILON
        });

        let final_snapshot = service.snapshot();
        assert!(final_snapshot.files.show_hidden);
        assert_eq!(final_snapshot.appearance.mode, theme::ModePreference::Light);
        assert!((final_snapshot.font.size - 16.0).abs() <= f32::EPSILON);
        assert_eq!(
            Gds::current().appearance().theme().mode_untracked(),
            theme::Mode::Light
        );
        assert!(
            (Gds::current().appearance().typography().size_untracked() - 16.0).abs()
                <= f32::EPSILON
        );
        assert_eq!(service.error().get_untracked(), None);
    });

    harness.shutdown();
    let saved: Preferences =
        toml::from_str(&std::fs::read_to_string(&path).expect("saved async preferences"))
            .expect("valid saved preferences");
    assert!(saved.files.show_hidden);
    assert_eq!(saved.appearance.mode, theme::ModePreference::Light);
    assert!((saved.font.size - 16.0).abs() <= f32::EPSILON);
}

#[test]
fn concurrent_theme_opacity_corners_and_font_edits_do_not_cancel_or_overwrite_each_other() {
    let directory = tempfile::tempdir().expect("configuration directory");
    let path = directory.path().join("settings.toml");
    let harness = Harness::new(path.clone());
    let waker = Arc::clone(&harness.waker);

    harness.with(|service| {
        // Start an async theme switch, then before it finishes apply synchronous opacity/corner
        // edits and an independent async font change in separate calls.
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
        assert!(
            (Gds::current().appearance().typography().size_untracked() - 17.0).abs()
                <= f32::EPSILON
        );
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
