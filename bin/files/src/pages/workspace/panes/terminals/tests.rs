#[test]
fn headless_window_teardown_with_disposed_child_owner_and_pending_failed_shell_does_not_panic() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use gds::{
        app::Gds,
        i18n::Language,
        service::{task_manager::Scope, terminal::Status},
    };
    use zgui::{
        app::Fonts,
        atlas::{MemorySink, TextureSink},
        bits::DamageSet,
        geom::{DevicePx, Size},
        platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
        prelude::GetUntracked,
        render::{
            ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities,
            RenderTarget, Renderer, TextureHandle,
        },
        runtime::AppError,
        scene::Scene,
    };
    use zgui_platform_headless::Harness;

    use super::TerminalDock;
    use crate::{
        entities::{
            location::{places::Places, volumes},
            preferences::{self, Preferences},
        },
        pages::workspace::{LaunchOptions, shell::Browser},
        shared::i18n as files_i18n,
    };

    #[derive(Default)]
    struct NoopRenderer {
        atlas: MemorySink,
        target: Option<RenderTarget>,
    }

    impl Renderer for NoopRenderer {
        fn capabilities(&self) -> RenderCapabilities {
            RenderCapabilities::MINIMAL
        }

        fn configure(&mut self, target: RenderTarget) {
            self.target = Some(target);
        }

        fn target(&self) -> Option<RenderTarget> {
            self.target
        }

        fn register_external(&mut self, _: ExternalTexture) -> TextureHandle {
            TextureHandle(0)
        }

        fn release_external(&mut self, _: TextureHandle) {}

        fn memory(&self) -> MemoryReport {
            MemoryReport::default()
        }

        fn draw(&mut self, _: &Scene, _: &DamageSet) -> FrameOutcome {
            FrameOutcome::Presented(FrameStats::default())
        }

        fn texture_sink(&mut self) -> &mut dyn TextureSink {
            &mut self.atlas
        }
    }

    fn noop_renderer(
        _: &Arc<dyn Surface>,
        target: RenderTarget,
    ) -> Result<Box<dyn Renderer>, AppError> {
        let mut renderer = NoopRenderer::default();
        renderer.configure(target);
        Ok(Box::new(renderer))
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("create home");

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("test runtime");
    let bg_scope = Scope::with_handle(runtime.handle().clone(), false);
    // Hold the only blocking worker until the window closes. Both real terminal
    // launches are queued, so teardown always observes the Starting state.
    let (entered, started) = std::sync::mpsc::sync_channel(1);
    let (release, gate) = tokio::sync::oneshot::channel::<()>();
    let worker = runtime.spawn_blocking(move || {
        entered.send(()).expect("test driver listening");
        let _ = gate.blocking_recv();
    });
    started
        .recv_timeout(Duration::from_secs(10))
        .expect("worker entered the launch gate");
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let driver_start = home.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(8);

        let browser = browser_slot.borrow().clone().expect("browser constructed");

        // Spawn inside a transient child Owner (mirroring a `<Show>` footer/header button),
        // then immediately dispose that child Owner before window teardown runs.
        let transient_button_owner = browser.services().owner.child();
        transient_button_owner.with(|| {
            TerminalDock(browser.context()).new_terminal_at(driver_start.clone());
        });
        transient_button_owner.cleanup();
        assert!(browser.chrome().terminal.get_untracked());
        assert_eq!(
            browser.services().terminals.inner.sessions.borrow().len(),
            1
        );

        // Spawn a second session whose `missing-shell` transition (`Starting -> Failed`) stays
        // pending on the background service without settling UI frames before `shut_down()`.
        let second_transient_owner = browser.services().owner.child();
        second_transient_owner.with(|| {
            TerminalDock(browser.context()).new_terminal_at(driver_start.clone());
        });
        second_transient_owner.cleanup();
        assert_eq!(
            browser.services().terminals.inner.sessions.borrow().len(),
            2
        );

        assert!(
            browser
                .services()
                .terminals
                .inner
                .sessions
                .borrow()
                .iter()
                .all(|session| session.terminal.status().get_untracked() == Status::Starting),
            "both launches must still be pending when the window closes"
        );

        harness.shut_down();
        assert!(
            browser.services().terminals.inner.sealed.get(),
            "window teardown must seal the terminal dock before shutting down sessions"
        );
        assert!(
            browser
                .services()
                .terminals
                .inner
                .sessions
                .borrow()
                .is_empty()
        );
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope: Scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let mut prefs = Preferences::default();
            prefs.terminal.shell = Some(home.join("missing-shell"));
            let _prefs = preferences::Service::install(prefs, &scope).expect("preferences");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: home.clone(),
                    home: home.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("headless terminal teardown harness");
    drop(release);
    runtime.block_on(worker).expect("launch gate finished");
}

#[test]
fn dock_shutdown_all_uses_pre_captured_scope_without_active_owner() {
    use std::cell::Cell;
    use std::sync::Arc;

    use gds::app::Gds;
    use gds::service::task_manager::Supervisor;
    use gds::service::terminal::SpawnOptions;
    use gds::ui::terminal::Terminal;
    use zgui::prelude::*;
    use zgui::reactive::{Mounted, RwSignal, TestWaker, install, set_frame_waker};

    use crate::entities::preferences::Preferences;
    use crate::pages::workspace::state::dock::{Dock, SessionEntry};

    let _ = install();
    set_frame_waker(Arc::new(TestWaker::default()));
    let supervisor = Supervisor::new(false).expect("supervisor");
    let scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");

    let root = Mounted::new();
    let dock = root.with(|| {
        let _app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
            scope.clone(),
        ));
        let dock = Dock::new();
        assert!(
            dock.shutdown_scope().is_some(),
            "Dock::new must capture shutdown Scope while Gds is installed"
        );
        let mut prefs = Preferences::default().terminal;
        prefs.shell = Some(temp.path().join("missing-shell"));
        let terminal = Terminal::spawn(
            SpawnOptions {
                cwd: temp.path().to_path_buf(),
                ..SpawnOptions::default()
            },
            prefs,
            &scope,
        )
        .expect("spawn terminal");
        dock.inner.sessions.borrow_mut().push(SessionEntry {
            id: 1,
            terminal,
            view_ref: NodeRef::new(),
            started_in: temp.path().to_path_buf(),
            custom_title: RwSignal::new_local(None),
            close_on_exit: gds::service::context_actions::CloseOnExit::Always,
            closing: Cell::new(false),
        });
        dock
    });

    // Unmount the root owner so `Gds::try_current()` is genuinely `None` (simulating teardown /
    // Drop after owner unwinding), and verify `shutdown_all` still seals and drains via the
    // pre-captured shutdown `Scope`.
    root.unmount();
    assert!(Gds::try_current().is_none());
    dock.shutdown_all(None);
    assert!(dock.inner.sealed.get());
    assert!(dock.inner.sessions.borrow().is_empty());

    supervisor.shutdown();
}
