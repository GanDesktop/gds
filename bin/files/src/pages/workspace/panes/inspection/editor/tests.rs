use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use gds::{app::Gds, appearance::theme, i18n::Language, service::task_manager::Supervisor};
use zgui::{
    app::Fonts,
    atlas::{MemorySink, TextureSink},
    bits::DamageSet,
    geom::{DevicePx, Size},
    platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
    reactive::flush,
    render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, TextureHandle,
    },
    runtime::AppError,
    scene::Scene,
};
use zgui_platform_headless::Harness;

use super::*;
use crate::{
    entities::{
        location::{places::Places, volumes},
        preferences::{Preferences, Service as PreferencesService},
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

fn with_test_browser(run: impl FnOnce(&Browser, &PathBuf) + 'static) {
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let bg_scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");
    let root_dir = temp.path().to_path_buf();
    let start_dir = root_dir.clone();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let body_slot = RefCell::new(Some(run));

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(8);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        if let Some(body) = body_slot.borrow_mut().take() {
            browser.0.owner.with(|| body(&browser, &root_dir));
        }
        harness.settle(4);
        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1280.0, 800.0)
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = crate::app::with_test_mime(Gds::install(scope.clone()));
            app.appearance().motion().set_enabled(false);
            let mut initial = Preferences::default();
            initial.appearance.source = theme::Source::Builtin;
            app.appearance()
                .theme()
                .apply(&initial.appearance)
                .expect("apply theme");
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = PreferencesService::install(initial, &scope).expect("install preferences");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start_dir.clone(),
                    home: start_dir.clone(),
                    picker: None,
                },
                volumes::Service::with_snapshot(scope, volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("headless browser harness");
    supervisor.shutdown();
}

#[test]
fn picker_dialogs_close_with_their_own_workspace() {
    use crate::pages::workspace::panes::Inspection;
    use zgui::reactive::Mounted;

    with_test_browser(|browser, dir| {
        let file = dir.join("shared.txt");
        std::fs::write(&file, b"hello").expect("create editable file");
        Inspection(browser).edit_path_properties(file.clone(), Some(EditTab::Basic));
        let picker_window = Mounted::new();
        let picker = picker_window.with(|| {
            Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: dir.clone(),
                    home: dir.clone(),
                    picker: Some(Default::default()),
                },
                browser.0.volumes.clone(),
                Rc::new(|_| {}),
            )
        });
        assert!(!Inspection(&picker).has_open_inspection_dialog());
        Inspection(&picker).edit_path_properties(file, Some(EditTab::Basic));
        assert!(Inspection(&picker).has_open_inspection_dialog());
        picker_window.unmount();
        assert!(Inspection(browser).has_open_inspection_dialog());
        assert!(Inspection(browser).cancel_inspection_dialog());
        assert!(!Inspection(browser).has_open_inspection_dialog());
    });
}

#[test]
fn dropping_item_editor_cleans_up_its_child_owner_arena_signals() {
    with_test_browser(|browser, dir| {
        let file = dir.join("sample.txt");
        std::fs::write(&file, b"hello").expect("write sample file");

        let editor =
            ItemEditor::from_path(browser.context(), file, Some(EditTab::Basic)).expect("editor");
        let current_path_sig = editor.0.current_path;
        let active_tab_sig = editor.0.active_tab;
        assert!(current_path_sig.try_get_untracked().is_some());
        assert!(active_tab_sig.try_get_untracked().is_some());

        drop(editor);
        assert!(
            current_path_sig.try_get_untracked().is_none(),
            "closing/dropping ItemEditor must dispose its child owner signals"
        );
        assert!(
            active_tab_sig.try_get_untracked().is_none(),
            "active_tab signal must be disposed when ItemEditor drops"
        );
        // Parent workspace owner must remain alive.
        assert!(browser.0.revision.try_get_untracked().is_some());
    });
}

#[cfg(unix)]
#[test]
fn rename_followed_by_ownership_error_propagates_new_path_and_keeps_dialog_open() {
    with_test_browser(|browser, dir| {
        let old_path = dir.join("old.txt");
        let new_path = dir.join("new.txt");
        std::fs::write(&old_path, b"payload").expect("write old file");
        std::fs::write(&new_path, b"renamed").expect("write renamed target");
        let new_identity = crate::features::file_operations::ownership::identity_of(&new_path)
            .expect("read new file identity");

        let editor = ItemEditor::from_path(browser.context(), old_path, Some(EditTab::Basic))
            .expect("editor");
        let closed = Rc::new(Cell::new(false));
        let closed_flag = Rc::clone(&closed);

        // Simulate a batch where Basic ran first, renamed `old.txt` -> `new.txt`, and failed chown
        // with EPERM (identity still valid), while Permissions is still queued behind it.
        *editor.0.save_phase.borrow_mut() = SavePhase::Saving(SaveBatch {
            pending: VecDeque::from([EditTab::Permissions]),
            expected_identity: None,
            first_problem: None,
            any_committed: false,
            tags_saved: false,
            close: Some(Box::new(move |_| closed_flag.set(true))),
        });
        let _ = editor.0.saving.try_set(true);

        editor.on_basic_done(BasicSaveOutcome {
            renamed: Some(CommittedRename {
                path: new_path.clone(),
                identity: Some(new_identity),
            }),
            favorite_updated: false,
            rename_failed: false,
            ownership: OwnershipOutcome::Failed {
                identity_lost: false,
            },
        });
        flush();

        assert_eq!(
            editor.current_path(),
            new_path,
            "current_path must update to committed rename destination even when ownership failed"
        );
        if let Some(perms) = editor.0.permissions.as_ref() {
            assert_eq!(
                perms.path_for_test(),
                new_path,
                "sibling permissions tab must be retargeted to new_path"
            );
        }
        assert!(
            !closed.get(),
            "dialog must stay open when ownership failed after rename"
        );
    });
}

#[cfg(unix)]
#[test]
fn rename_with_lost_identity_halts_dependent_tabs_and_preserves_new_path() {
    with_test_browser(|browser, dir| {
        let old_path = dir.join("a.txt");
        let new_path = dir.join("b.txt");
        std::fs::write(&old_path, b"payload").expect("write old file");

        let editor = ItemEditor::from_path(browser.context(), old_path, Some(EditTab::Basic))
            .expect("editor");
        let closed = Rc::new(Cell::new(false));
        let closed_flag = Rc::clone(&closed);

        *editor.0.save_phase.borrow_mut() = SavePhase::Saving(SaveBatch {
            pending: VecDeque::from([EditTab::Tags, EditTab::Permissions]),
            expected_identity: None,
            first_problem: None,
            any_committed: false,
            tags_saved: false,
            close: Some(Box::new(move |_| closed_flag.set(true))),
        });
        let _ = editor.0.saving.try_set(true);

        editor.on_basic_done(BasicSaveOutcome {
            renamed: Some(CommittedRename {
                path: new_path.clone(),
                identity: None,
            }),
            favorite_updated: false,
            rename_failed: false,
            ownership: OwnershipOutcome::Failed {
                identity_lost: true,
            },
        });
        flush();

        assert_eq!(editor.current_path(), new_path);
        assert!(!editor.is_saving_untracked(), "batch must halt immediately");
        assert!(
            !closed.get(),
            "dialog must remain open when identity is lost"
        );
        assert_eq!(
            editor.0.active_tab.try_get_untracked().as_deref(),
            Some("basic")
        );
    });
}

#[cfg(unix)]
#[test]
fn cancelled_permissions_step_keeps_dialog_open_on_permissions_tab() {
    with_test_browser(|browser, dir| {
        let folder = dir.join("folder");
        std::fs::create_dir(&folder).expect("create folder");

        let editor =
            ItemEditor::from_path(browser.context(), folder, Some(EditTab::Basic)).expect("editor");
        let closed = Rc::new(Cell::new(false));
        let closed_flag = Rc::clone(&closed);

        *editor.0.save_phase.borrow_mut() = SavePhase::Saving(SaveBatch {
            pending: VecDeque::new(),
            expected_identity: None,
            first_problem: None,
            any_committed: false,
            tags_saved: false,
            close: Some(Box::new(move |_| closed_flag.set(true))),
        });
        let _ = editor.0.saving.try_set(true);

        editor.on_step_done(
            EditTab::Permissions,
            StepOutcome::Cancelled { committed: true },
        );
        flush();

        assert!(
            !closed.get(),
            "cancelling recursive permissions must not close the Properties dialog"
        );
        assert_eq!(
            editor.0.active_tab.try_get_untracked().as_deref(),
            Some("permissions")
        );
    });
}
