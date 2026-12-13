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
        context_actions::{
            IconSpec, ScriptCatalog, ScriptDirs, ScriptsRegistry, load_scripts_from_dirs,
        },
        plugins_js::{
            PluginRegistry, PluginRuntimeConfig, PluginSearchDirs, load_plugins_from_dirs,
        },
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
    prelude::{Callable, GetUntracked},
    render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, TextureHandle,
    },
    runtime::AppError,
    scene::Scene,
};
use zgui_platform_headless::Harness;

use super::{map_icon, start_plugin_menu_probe};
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
            model::{Contents, Prompt, Row},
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

fn wait_until<A: AppHandler>(
    harness: &mut Harness<A>,
    timeout: Duration,
    description: &str,
    mut ready: impl FnMut() -> bool,
) {
    let deadline = Instant::now() + timeout;
    'wait: loop {
        harness.pump();
        let outcome = zgui::reactive::flush();
        if ready() {
            break 'wait;
        }
        if outcome.needs_another_frame {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            continue;
        }
        let surfaces = harness.platform().offscreens();
        while !harness.platform().has_pending_wakes()
            && !surfaces.iter().any(|surface| surface.has_pending_redraw())
        {
            if ready() {
                break 'wait;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            std::thread::yield_now();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
    }
    harness.settle(4);
}

fn build_fixture_scripts(root: &std::path::Path, marker_path: &std::path::Path) -> ScriptCatalog {
    let scripts_dir = root.join("scripts");
    let nested_scripts = scripts_dir.join("Convert");
    fs::create_dir_all(&nested_scripts).expect("create scripts dir");

    let script = nested_scripts.join("to-upper.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s|%s|%s' \"$1\" \"$GDS_FILES_SURFACE\" \"$GDS_FILES_SELECTED_COUNT\" > \"{}\"\necho done-ok\n",
            marker_path.display()
        ),
    )
    .expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod script");
    }

    let dirs = ScriptDirs {
        script_dirs: vec![(scripts_dir, true)],
    };
    let catalog = load_scripts_from_dirs(&dirs);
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
fn drop_in_scripts_inject_execute_with_env_and_hide_on_remote_and_picker() {
    let temp = tempfile::tempdir().expect("tempdir");
    let work_dir = temp.path().join("work");
    fs::create_dir_all(&work_dir).expect("create work dir");
    let note = work_dir.join("notes.txt");
    fs::write(&note, "hello").expect("write note");
    let marker = temp.path().join("script-marker.txt");

    let catalog = build_fixture_scripts(temp.path(), &marker);
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let driver_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let work_dir_for_view = work_dir.clone();
    let catalog_for_view = catalog;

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

            // 1. Local file selection: Scripts submenu contains nested folder & triggers script.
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
                            let script_item =
                                find_item(nested, "to-upper.sh").expect("nested script item");
                            match script_item {
                                MenuEntry::Item { on_select, .. } => on_select.run(()),
                                _ => panic!("expected script MenuEntry::Item"),
                            }
                        }
                        _ => panic!("expected nested script submenu"),
                    }
                }
                _ => panic!("expected Scripts submenu"),
            }

            // 2. Directory background menu: Scripts submenu is also available.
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
            assert!(find_item(&bg_entries, "脚本").is_some());

            // 3. Remote SFTP selection: drop-in scripts stay hidden.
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
            assert!(find_item(&rem_entries, "脚本").is_none());

            // 4. Picker mode: scripts stay hidden.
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
            assert!(find_item(&picker_entries, "脚本").is_none());
        });

        // Wait for the triggered script to finish and write its marker file.
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "script marker and background task release",
            || marker.exists() && !browser.context().has_background_tasks_untracked(),
        );
        assert_eq!(
            fs::read_to_string(&marker).expect("script marker written"),
            format!("{}|selection|1", note.display())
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
                ApplicationService::install(ScriptsRegistry::from_catalog(
                    catalog_for_view.clone(),
                ));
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

#[test]
fn js_plugins_probe_execute_with_workspace_host_and_hide_in_picker() {
    let temp = tempfile::tempdir().expect("tempdir");
    let plugins_dir = temp.path().join("plugins");
    let work_dir = temp.path().join("project");
    fs::create_dir_all(&plugins_dir).expect("create plugins dir");
    fs::create_dir_all(&work_dir).expect("create work dir");
    let note = work_dir.join("notes.txt");
    fs::write(&note, "hello plugin").expect("write note");
    fs::write(work_dir.join("marker.json"), r#"{"tag":"alpha"}"#).expect("write marker.json");
    let output_path = temp.path().join("plugin-out.txt");
    let prompt_cancelled_path = temp.path().join("prompt-cancelled.txt");

    fs::write(
        plugins_dir.join("demo.js"),
        format!(
            r#"
export default {{
  apiVersion: 1,
  id: "demo",
  actions: [
    {{
      id: "static-js",
      label: {{ default: "Static JS", "zh-CN": "静态JS" }},
      placement: "top_level",
      when: {{ mimeTypes: ["text/plain"] }},
      async run(ctx, api) {{
        const reply = await api.ui.prompt({{ title: "输入名称", placeholder: "name" }});
        await api.fs.writeText({prompt_out:?}, reply === null ? "cancelled" : reply);
      }},
    }},
    {{
      id: "fn-when-js",
      label: (ctx) => `脚本项(${{ctx.items.length}})`,
      placement: "top_level",
      async when(ctx, probe) {{
        const marker = await probe.fs.findUp(ctx.currentDir, "marker.json", {{ maxDepth: 2 }});
        return marker !== null && probe.mime.isSubclass(ctx.items[0].mime, "text/plain");
      }},
      run() {{}},
    }},
    {{
      id: "sftp-only",
      label: "检查远程 SFTP",
      placement: "top_level",
      when: {{ schemes: ["sftp"] }},
      run() {{}},
    }},
  ],
  providers: [
    {{
      id: "marker-provider",
      placement: "top_level",
      when: (ctx) => ctx.currentDir !== null,
      async resolve(ctx, probe) {{
        const markerPath = await probe.fs.findUp(ctx.currentDir, "marker.json", {{ maxDepth: 2 }});
        if (!markerPath) return null;
        const data = JSON.parse(await probe.fs.readText(markerPath));
        return [
          {{
            id: "run-marker",
            label: `运行:${{data.tag}}`,
            async run(runCtx, api) {{
              api.task.setLabel("插件执行中");
              api.task.setDetail("step 1");
              const res = await api.task.exec(["sh", "-c", "printf 'ok'"]);
              await api.fs.writeText({out_path:?}, `${{data.tag}}|${{runCtx.items[0].name}}|${{res.stdout}}`);
              api.ui.notify("完成", {{ level: "success" }});
            }},
          }},
        ];
      }},
    }},
  ],
}};
"#,
            out_path = output_path.display().to_string(),
            prompt_out = prompt_cancelled_path.display().to_string(),
        ),
    )
    .expect("write demo.js");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let scope = supervisor.scope();
    let plugin_catalog =
        supervisor
            .block_on_named("Load fixture JS plugins", {
                let scope = scope.clone();
                let dirs = PluginSearchDirs {
                    plugin_dirs: vec![(plugins_dir, true)],
                };
                async move {
                    load_plugins_from_dirs(&dirs, PluginRuntimeConfig::default(), &scope).await
                }
            })
            .expect("load plugins");
    assert!(
        plugin_catalog.diagnostics.is_empty(),
        "unexpected plugin diagnostics: {:?}",
        plugin_catalog.diagnostics
    );

    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let bg_scope = scope.clone();
    let driver_scope = scope;
    let work_dir_for_view = work_dir.clone();
    let work_dir_for_driver = work_dir;
    let catalog_for_view = plugin_catalog;

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1280.0),
            DevicePx(800.0),
        )));
        harness.settle(8);

        let browser = browser_slot.borrow().clone().expect("browser mounted");

        let file_row = Row::File(Entry::new(
            note.clone(),
            OsString::from("notes.txt"),
            EntryKind::File,
            Some(12),
            None,
            EntryDetails::default(),
        ));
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

        let target = browser.read_untracked(|state| SelectionTarget::from_state(state, file_key));
        let surface = Surface::Selection {
            target,
            x: 20.0,
            y: 20.0,
        };

        // Start async JS probe (grace window + dynamic when/provider resolution).
        browser
            .context()
            .services()
            .menus
            .set_surface(surface.clone());
        start_plugin_menu_probe(browser.context(), &surface);

        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "JS plugin menu probe resolution",
            || {
                browser
                    .context()
                    .services()
                    .menus
                    .plugin_probe
                    .current_resolved()
                    .is_some()
            },
        );

        let (_, _, entries) =
            context_popup_entries(browser.context(), surface).expect("selection menu");
        assert!(
            find_item(&entries, "静态JS").is_some(),
            "missing static JS item"
        );
        assert!(
            find_item(&entries, "脚本项(1)").is_some(),
            "missing async fn-when JS item"
        );
        assert!(
            find_item(&entries, "检查远程 SFTP").is_none(),
            "sftp-only JS item must not appear on local file"
        );
        let Some(MenuEntry::Item {
            on_select: run_provider,
            ..
        }) = find_item(&entries, "运行:alpha")
        else {
            panic!("missing dynamic provider item");
        };
        let Some(MenuEntry::Item {
            on_select: run_prompt,
            ..
        }) = find_item(&entries, "静态JS")
        else {
            panic!("missing static JS item");
        };

        // 1. Trigger dynamic provider item and verify full WorkspacePluginHost round-trip.
        run_provider.run(());
        wait_until(
            &mut harness,
            Duration::from_secs(5),
            "provider output and background task release",
            || output_path.exists() && !browser.context().has_background_tasks_untracked(),
        );
        assert_eq!(
            fs::read_to_string(&output_path).expect("provider output written"),
            "alpha|notes.txt|ok"
        );

        // 2. Trigger prompt action, confirm `Prompt::PluginInput` opens, then cancel via Escape/cancel_prompt.
        run_prompt.run(());
        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "Prompt::PluginInput to open",
            || {
                matches!(
                    browser.context().prompts().active().get_untracked(),
                    Prompt::PluginInput(_)
                )
            },
        );
        assert!(matches!(
            browser.context().prompts().active().get_untracked(),
            Prompt::PluginInput(_)
        ));
        browser.context().cancel_prompt();

        wait_until(
            &mut harness,
            Duration::from_secs(3),
            "cancelled prompt output and background task release",
            || {
                prompt_cancelled_path.exists()
                    && !browser.context().has_background_tasks_untracked()
            },
        );
        assert_eq!(
            fs::read_to_string(&prompt_cancelled_path).expect("cancelled prompt recorded"),
            "cancelled"
        );

        // 3. Remote SFTP selection exposes scheme-matched JS plugin actions.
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
        assert!(find_item(&rem_entries, "检查远程 SFTP").is_some());
        assert!(find_item(&rem_entries, "静态JS").is_none());

        // 4. Picker mode must suppress JS plugins as well.
        browser.context().services().owner.with(|| {
            let picker_browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: work_dir_for_driver.clone(),
                    home: work_dir_for_driver.clone(),
                    picker: Some(pick_files::Options::default()),
                },
                volumes::Service::with_snapshot(driver_scope.clone(), volumes::Snapshot::default()),
                Rc::new(|_| {}),
            );
            let picker_key = file_row.key();
            picker_browser.update(|state| {
                let tab = state.tab_mut();
                tab.navigation.cancel_pending();
                tab.contents = Contents::Directory;
                tab.rows = vec![file_row];
                tab.navigation
                    .view_mut()
                    .selection
                    .set_single(picker_key.clone());
            });
            let picker_target = picker_browser
                .read_untracked(|state| SelectionTarget::from_state(state, picker_key));
            let (_, _, picker_entries) = context_popup_entries(
                picker_browser.context(),
                Surface::Selection {
                    target: picker_target,
                    x: 10.0,
                    y: 10.0,
                },
            )
            .expect("picker menu");
            assert!(find_item(&picker_entries, "静态JS").is_none());
            assert!(find_item(&picker_entries, "脚本项(1)").is_none());
            assert!(find_item(&picker_entries, "运行:alpha").is_none());
        });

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
                ApplicationService::install(PluginRegistry::from_catalog(catalog_for_view.clone()));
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
