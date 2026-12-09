use std::{
    cell::RefCell,
    ffi::OsString,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gds::{
    app::{ApplicationService, Gds},
    i18n::Language,
    service::{
        context_actions::{IconSpec, Registry, SearchDirs, load_from_dirs},
        remote,
        task_manager::Supervisor,
    },
    ui::{
        IconName,
        menu::{MenuEntry, MenuIcon},
    },
};
use zgui::{
    app::Fonts,
    atlas::{MemorySink, TextureSink},
    bits::DamageSet,
    geom::{DevicePx, Size},
    platform::{AppHandler, PlatformError, Surface as PlatformSurface, SurfaceEvent},
    prelude::Callable,
    render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, TextureHandle,
    },
    runtime::AppError,
    scene::Scene,
};
use zgui_platform_headless::Harness;

use super::map_icon;
use crate::{
    entities::{
        file::directory::{Entry, EntryDetails, EntryKind, MimeCatalog},
        location::{Location, places::Places, volumes},
        preferences::{self, Preferences},
    },
    features::pick_files,
    pages::workspace::{
        LaunchOptions,
        panes::menus::entries::context_popup_entries,
        shell::Browser,
        state::{
            menus::{DirectoryTarget, SelectionTarget, Surface},
            model::{Contents, Row},
        },
    },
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
    _: &Arc<dyn PlatformSurface>,
    target: RenderTarget,
) -> Result<Box<dyn Renderer>, AppError> {
    let mut renderer = NoopRenderer::default();
    renderer.configure(target);
    Ok(Box::new(renderer))
}

fn build_fixture_catalog(
    root: &std::path::Path,
    marker_path: &std::path::Path,
) -> gds::service::context_actions::Catalog {
    let actions_dir = root.join("actions");
    let scripts_dir = root.join("scripts");
    let nested_scripts = scripts_dir.join("Convert");
    fs::create_dir_all(&actions_dir).expect("create actions dir");
    fs::create_dir_all(&nested_scripts).expect("create scripts dir");

    let custom_icon = root.join("badge.svg");
    fs::write(
        &custom_icon,
        b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><circle cx='8' cy='8' r='6'/></svg>",
    )
    .expect("write icon");

    let toml = format!(
        r#"
version = 1

[[actions]]
id = "top-text"
label = {{ default = "Inspect Text", "zh-CN" = "检查文本" }}
tooltip = "Show text metadata"
icon = "file-text"
placement = "top_level"
[actions.when]
mime_types = ["text/plain"]
[actions.run]
argv = ["sh", "-c", "printf '%%s|%%s|%%s' \"$1\" \"$GDS_FILES_SURFACE\" \"$GDS_FILES_SELECTED_COUNT\" > \"$2\"; echo done-ok", "_", "%b", "{marker}"]
mode = "background"

[[actions]]
id = "grouped-action"
label = "Theme Action"
icon = {{ theme = "utilities-terminal", fallback = "terminal" }}
[actions.when]
kinds = ["file"]
[actions.run]
argv = ["true", "%F"]

[[actions]]
id = "bg-action"
label = "Init Folder"
icon = {{ path = "{icon_path}", fallback = "folder-plus" }}
placement = "top_level"
[actions.when]
surface = "background"
[actions.run]
argv = ["true", "%C"]

[[actions]]
id = "sftp-copy"
label = "Inspect Remote SFTP"
placement = "top_level"
[actions.when]
schemes = ["sftp"]
[actions.run]
argv = ["true", "%u"]
"#,
        icon_path = custom_icon.display(),
        marker = marker_path.display()
    );
    fs::write(actions_dir.join("10-demo.toml"), toml).expect("write toml");

    let script = nested_scripts.join("to-upper.sh");
    fs::write(&script, "#!/bin/sh\necho ok\n").expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod script");
    }

    let dirs = SearchDirs {
        action_dirs: vec![(actions_dir, true)],
        script_dirs: vec![(scripts_dir, true)],
    };
    let catalog = load_from_dirs(&dirs);
    assert!(
        catalog.diagnostics.is_empty(),
        "unexpected fixture diagnostics: {:?}",
        catalog.diagnostics
    );
    catalog
}

fn find_item<'a>(entries: &'a [MenuEntry], label: &str) -> Option<&'a MenuEntry> {
    entries.iter().find(|entry| match entry {
        MenuEntry::Item { label: l, .. } | MenuEntry::Submenu { label: l, .. } => l == label,
        MenuEntry::Separator | MenuEntry::Checkbox { .. } | MenuEntry::Label(_) => false,
    })
}

#[test]
fn icon_spec_maps_builtin_theme_and_path_variants() {
    assert_eq!(
        map_icon(&IconSpec::Auto("terminal".into())),
        Some(MenuIcon::Builtin(IconName::Terminal))
    );
    assert_eq!(
        map_icon(&IconSpec::Auto("git-gui".into())),
        Some(MenuIcon::Themed {
            name: "git-gui".into(),
            fallback: None,
        })
    );
    assert_eq!(
        map_icon(&IconSpec::Builtin("nonexistent-icon".into())),
        None
    );
    assert_eq!(
        map_icon(&IconSpec::Theme {
            name: "utilities-terminal".into(),
            fallback: Some("terminal".into()),
        }),
        Some(MenuIcon::Themed {
            name: "utilities-terminal".into(),
            fallback: Some(IconName::Terminal),
        })
    );
    assert_eq!(
        map_icon(&IconSpec::Path {
            path: PathBuf::from("/tmp/example.svg"),
            fallback: Some("sparkles".into()),
        }),
        Some(MenuIcon::Path {
            path: PathBuf::from("/tmp/example.svg"),
            fallback: Some(IconName::Sparkles),
        })
    );
}

#[test]
fn custom_actions_and_scripts_inject_and_execute_but_hide_in_picker() {
    let temp = tempfile::tempdir().expect("tempdir");
    let work_dir = temp.path().join("work");
    fs::create_dir_all(&work_dir).expect("create work dir");
    let note = work_dir.join("notes.txt");
    fs::write(&note, "hello").expect("write note");
    let marker = temp.path().join("background-marker.txt");

    let catalog = build_fixture_catalog(temp.path(), &marker);
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let driver_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let work_dir_for_view = work_dir.clone();
    let catalog_for_view = catalog.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(8);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        browser.services().owner.with(|| {
            let file_entry = Entry::new(
                note.clone(),
                OsString::from("notes.txt"),
                EntryKind::File,
                Some(5),
                None,
                EntryDetails::default(),
            );
            let file_row = Row::File(file_entry);
            let file_key = file_row.key();

            browser.update(|state| {
                let tab = state.tab_mut();
                tab.navigation.cancel_pending();
                tab.contents = Contents::Directory;
                tab.rows = vec![file_row.clone()];
                tab.navigation
                    .view_mut()
                    .selection
                    .set_single(file_key.clone());
            });

            // 1. Local file selection: zh-CN top-level item, Actions submenu, and Scripts submenu.
            let sel_target =
                browser.read_untracked(|state| SelectionTarget::from_state(state, file_key));
            let (_, _, entries) = context_popup_entries(
                browser.context(),
                Surface::Selection {
                    target: sel_target,
                    x: 10.0,
                    y: 10.0,
                },
            )
            .expect("selection menu");

            let top = find_item(&entries, "检查文本").expect("localized top-level action");
            match top {
                MenuEntry::Item {
                    icon,
                    tooltip,
                    on_select,
                    ..
                } => {
                    assert_eq!(*icon, Some(MenuIcon::Builtin(IconName::FileText)));
                    assert_eq!(tooltip.as_deref(), Some("Show text metadata"));
                    // Trigger real background execution via the menu callback.
                    on_select.run(());
                }
                _ => panic!("expected top-level MenuEntry::Item"),
            }

            let actions_sub = find_item(&entries, "操作").expect("Actions submenu");
            match actions_sub {
                MenuEntry::Submenu {
                    entries: children, ..
                } => {
                    assert!(find_item(children, "Theme Action").is_some());
                }
                _ => panic!("expected Actions submenu"),
            }

            let scripts_sub = find_item(&entries, "脚本").expect("Scripts submenu");
            match scripts_sub {
                MenuEntry::Submenu {
                    entries: children, ..
                } => {
                    let folder = find_item(children, "Convert").expect("nested script folder");
                    match folder {
                        MenuEntry::Submenu {
                            entries: nested, ..
                        } => {
                            assert!(find_item(nested, "to-upper.sh").is_some());
                        }
                        _ => panic!("expected nested script submenu"),
                    }
                }
                _ => panic!("expected Scripts submenu"),
            }
            assert!(
                find_item(&entries, "Init Folder").is_none(),
                "background-only action must not appear on file selection"
            );
            assert!(
                find_item(&entries, "Inspect Remote SFTP").is_none(),
                "sftp-only action must not appear on local file"
            );

            // 2. Directory background menu: background action appears, selection actions do not.
            let dir_target = browser
                .read_untracked(DirectoryTarget::from_state)
                .expect("dir target");
            let (_, _, bg_entries) = context_popup_entries(
                browser.context(),
                Surface::Directory {
                    target: dir_target,
                    x: 10.0,
                    y: 10.0,
                },
            )
            .expect("directory menu");
            assert!(find_item(&bg_entries, "Init Folder").is_some());
            assert!(find_item(&bg_entries, "检查文本").is_none());

            // 3. Remote SFTP selection: only SFTP action appears, never local actions or scripts.
            let remote_addr =
                remote::Address::parse("sftp://host.example/srv/app.txt").expect("sftp uri");
            let remote_row = Row::Remote(remote::Entry {
                address: remote_addr.clone(),
                name: "app.txt".to_owned(),
                kind: remote::EntryKind::File,
                size: Some(12),
                modified: None,
            });
            let remote_key = remote_row.key();
            browser.update(|state| {
                let tab = state.tab_mut();
                let req = tab.navigation.prepare_open(
                    Location::Remote(remote_addr.parent().expect("parent")),
                    None,
                    Default::default(),
                );
                tab.navigation
                    .finish_load(&req, Ok(None))
                    .expect("finish remote load");
                tab.rows = vec![remote_row.clone()];
                tab.navigation
                    .view_mut()
                    .selection
                    .set_single(remote_key.clone());
            });
            let rem_target =
                browser.read_untracked(|state| SelectionTarget::from_state(state, remote_key));
            let (_, _, rem_entries) = context_popup_entries(
                browser.context(),
                Surface::Selection {
                    target: rem_target,
                    x: 10.0,
                    y: 10.0,
                },
            )
            .expect("remote menu");
            assert!(find_item(&rem_entries, "Inspect Remote SFTP").is_some());
            assert!(find_item(&rem_entries, "检查文本").is_none());
            assert!(find_item(&rem_entries, "脚本").is_none());

            // 4. Picker mode: all custom actions and scripts stay hidden.
            let picker_browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: work_dir.clone(),
                    home: work_dir.clone(),
                    picker: Some(pick_files::Options::default()),
                },
                volumes::Service::with_snapshot(driver_scope.clone(), volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            let picker_file_key = file_row.key();
            picker_browser.update(|state| {
                let tab = state.tab_mut();
                tab.navigation.cancel_pending();
                tab.contents = Contents::Directory;
                tab.rows = vec![file_row];
                tab.navigation
                    .view_mut()
                    .selection
                    .set_single(picker_file_key.clone());
            });
            let picker_target = picker_browser
                .read_untracked(|state| SelectionTarget::from_state(state, picker_file_key));
            let (_, _, picker_entries) = context_popup_entries(
                picker_browser.context(),
                Surface::Selection {
                    target: picker_target,
                    x: 10.0,
                    y: 10.0,
                },
            )
            .expect("picker menu");
            assert!(find_item(&picker_entries, "检查文本").is_none());
            assert!(find_item(&picker_entries, "操作").is_none());
            assert!(find_item(&picker_entries, "脚本").is_none());
        });

        // Wait for the triggered background action to finish and write its marker file.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            harness.settle(4);
            if marker.exists() && !browser.context().has_background_tasks_untracked() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            fs::read_to_string(&marker).expect("background action marker written"),
            "notes.txt|selection|1"
        );
        assert!(
            !browser.context().has_background_tasks_untracked(),
            "background task lease should be released after completion"
        );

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
            let app = MimeCatalog::install_fixture(Gds::install(scope.clone()));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            let _prefs =
                preferences::Service::install(Preferences::default(), &scope).expect("prefs");
            app.with(|| {
                ApplicationService::install(Registry::from_catalog(catalog_for_view.clone()));
            });
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: work_dir_for_view.clone(),
                    home: work_dir_for_view.clone(),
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
