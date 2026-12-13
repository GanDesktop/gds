use super::{Gds, test_support::NotifyWaker};
use crate::service::task_manager::Supervisor;
use std::{sync::Arc, time::Duration};
use zgui::reactive::{
    FrameWaker, Mounted, RwSignal, background, blocking, flush, install, prelude::*,
    set_frame_waker, spawn_local,
};

const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

#[test]
fn background_and_blocking_survive_ephemeral_supervisor_shutdown() {
    install().expect("install reactive runtime");
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);

    let first_supervisor = Supervisor::new(false).expect("start first I/O supervisor");
    let first_root = Mounted::new();
    let primed = first_root.with(|| {
        let _gds = Gds::install(first_supervisor.scope());
        let primed = RwSignal::new(false);
        let _task = spawn_local(async move {
            assert_eq!(blocking(|| 1_u32).await, 1);
            primed.set(true);
        });
        primed
    });
    waker.wait_until(WAIT_TIMEOUT, || primed.get_untracked());
    first_root.unmount();
    first_supervisor.shutdown();

    let second_supervisor = Supervisor::new(false).expect("start second I/O supervisor");
    let second_root = Mounted::new();
    let outcome = second_root.with(|| {
        let _gds = Gds::install(second_supervisor.scope());
        let outcome = RwSignal::new(None);
        let _task = spawn_local(async move {
            let blocked = blocking(|| 42).await;
            let async_bg = background(async {
                let (tx, rx) = tokio::sync::oneshot::channel();
                tokio::spawn(async move {
                    tokio::task::yield_now().await;
                    let _ = tx.send(7_u32);
                });
                tokio::time::timeout(WAIT_TIMEOUT, rx)
                    .await
                    .expect("background Tokio timer driver alive")
                    .expect("background task delivered result")
            })
            .await;
            let (ui_tx, ui_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                tokio::task::yield_now().await;
                let _ = ui_tx.send(());
            });
            tokio::time::timeout(WAIT_TIMEOUT, ui_rx)
                .await
                .expect("entered Tokio timer driver alive")
                .expect("spawned task on entered Tokio runtime completed");
            outcome.set(Some((blocked, async_bg)));
        });
        outcome
    });
    waker.wait_until(WAIT_TIMEOUT, || outcome.get_untracked().is_some());
    assert_eq!(outcome.get_untracked(), Some((42, 7)));

    second_root.unmount();
    second_supervisor.shutdown();
}

#[test]
fn application_root_releases_services_after_its_last_client_drops() {
    use std::rc::Rc;
    install().expect("install reactive runtime");
    let root = Mounted::new();
    let owner = root.owner().clone();
    let service = root.with(|| Gds::install(Default::default()));
    let weak = Rc::downgrade(&service.services);
    assert!(
        root.with(zgui::reactive::use_local_context::<super::RootContext>)
            .is_some()
    );
    let usage = root.with(Gds::try_current).unwrap();
    assert!(std::ptr::eq(usage.services(), service.services()));
    drop(usage);
    drop(service);
    assert!(root.with(Gds::try_current).is_some());
    root.unmount();
    assert!(owner.with(Gds::try_current).is_none());
    assert!(weak.upgrade().is_none());

    let next = Mounted::new();
    next.with(|| {
        Gds::install(Default::default());
    });
    assert!(owner.with(Gds::try_current).is_none());
    assert!(next.with(Gds::try_current).is_some());
    next.unmount();
}

#[test]
fn application_service_lives_with_owner_and_drops_on_unmount() {
    use super::ApplicationService;
    use std::rc::Rc;

    install().expect("install reactive runtime");
    let root = Mounted::new();
    let owner = root.owner().clone();
    let weak = root.with(|| {
        let value = Rc::new(42_u32);
        let weak = Rc::downgrade(&value);
        ApplicationService::install(value);
        weak
    });

    let child = root.with(Mounted::new);
    assert_eq!(
        child.with(ApplicationService::<Rc<u32>>::get).as_deref(),
        Some(&42)
    );
    child.unmount();
    assert_eq!(
        root.with(ApplicationService::<Rc<u32>>::get).as_deref(),
        Some(&42)
    );

    root.unmount();
    assert!(owner.with(ApplicationService::<Rc<u32>>::get).is_none());
    assert!(weak.upgrade().is_none());
}

#[test]
fn process_resources_run_scoped_shuts_down_supervisor_on_early_error() {
    use super::ProcessResources;
    use std::rc::Rc;

    #[cfg(feature = "logs")]
    let process = Rc::new(ProcessResources::new(false, None).expect("process resources"));
    #[cfg(not(feature = "logs"))]
    let process = Rc::new(ProcessResources::new(false).expect("process resources"));

    let token = process.supervisor.scope().token();
    let result: Result<(), &str> = process.run_scoped(|_| Err("early failure"));
    assert_eq!(result, Err("early failure"));
    assert!(
        token.is_cancelled(),
        "run_scoped must shut down the supervisor even when startup fails early"
    );
}

#[cfg(feature = "ui")]
#[test]
fn bootstrap_initializes_i18n_before_notices_and_deduplicates_settings_errors() {
    use super::bootstrap::{UiBootstrap, observe_settings_errors, setup_ui};
    use crate::appearance::{theme, typography};
    use crate::i18n::{Catalog, Language};

    install().expect("install reactive runtime");
    let supervisor = Supervisor::new(false).expect("supervisor");
    let root = Mounted::new();
    let (app, error_sig) = root.with(|| {
        let app = Gds::install(supervisor.scope());
        let catalog = Catalog::new(Language::Chinese, &[]).expect("bundled Chinese catalog");
        let mut appearance = theme::Appearance::default();
        let font = typography::Preferences::default();
        setup_ui(
            &app,
            UiBootstrap {
                catalog,
                logs: None,
                settings_load_error: Some("bad toml".to_owned()),
                appearance: &mut appearance,
                font: &font,
                animations_enabled: Some(false),
            },
        )
        .expect("bootstrap ui");

        let error_sig = RwSignal::new_local(None::<String>);
        observe_settings_errors(&app, error_sig.read_only());
        (app, error_sig)
    });
    flush();

    let items = app.ui().notifications().pending_summaries();
    assert_eq!(items.len(), 1);
    assert!(
        items[0].contains("无法读取已保存的设置") && items[0].contains("bad toml"),
        "startup settings notice must localize via installed catalog, got: {}",
        items[0]
    );

    error_sig.set(Some("disk full".to_owned()));
    flush();
    assert_eq!(app.ui().notifications().pending_summaries().len(), 2);

    // Repeating the same error string must not spam duplicate notifications.
    error_sig.set(Some("disk full".to_owned()));
    flush();
    assert_eq!(app.ui().notifications().pending_summaries().len(), 2);

    // A distinct error string reports a fresh localized save failure.
    error_sig.set(Some("permission denied".to_owned()));
    flush();
    let final_items = app.ui().notifications().pending_summaries();
    assert_eq!(final_items.len(), 3);
    assert!(
        final_items
            .iter()
            .any(|summary| summary.contains("更改已生效") && summary.contains("permission denied")),
        "settings save error must localize via bundled settings-save-failed key"
    );

    drop(app);
    root.unmount();
    supervisor.shutdown();
}

#[cfg(feature = "ui")]
#[test]
fn application_trait_installs_gds_before_mount_and_propagates_errors() {
    use super::bootstrap::{Application, EventLoopConfig, mount_for_test};
    use super::{ApplicationService, ProcessResources};
    use std::cell::Cell;
    use std::rc::Rc;

    struct TestApp {
        process: Rc<ProcessResources>,
        mounted: Rc<Cell<bool>>,
        fail: bool,
    }

    impl Application for TestApp {
        fn event_loop(&self) -> EventLoopConfig {
            EventLoopConfig::new("io.github.GanDesktop.Test")
        }

        fn process(&self) -> &ProcessResources {
            &self.process
        }

        fn mount(self, app: &Gds) -> anyhow::Result<()> {
            assert!(
                Gds::try_current().is_some(),
                "Gds must be installed before mount runs"
            );
            app.with(|| ApplicationService::install(Rc::new(7_u32)));
            assert_eq!(
                app.with(ApplicationService::<Rc<u32>>::get).as_deref(),
                Some(&7)
            );
            self.mounted.set(true);
            if self.fail {
                anyhow::bail!("mount failed");
            }
            Ok(())
        }
    }

    install().expect("install reactive runtime");
    let process = Rc::new(ProcessResources::new(false, None).expect("process"));
    let mounted = Rc::new(Cell::new(false));
    let root = Mounted::new();
    let result = root.with(|| {
        mount_for_test(TestApp {
            process: process.clone(),
            mounted: mounted.clone(),
            fail: true,
        })
    });
    assert!(mounted.get(), "mount must execute");
    assert!(
        result
            .expect_err("mount error must propagate")
            .to_string()
            .contains("mount failed")
    );
    root.unmount();
    process.supervisor.shutdown();
}
