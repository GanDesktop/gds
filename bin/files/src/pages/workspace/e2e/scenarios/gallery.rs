//! Visual gallery capture scenario and hermetic sandbox launcher for the Files workspace.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use gds::app::Gds;
use gds::appearance::theme::{Appearance, BuiltinTheme, ModePreference, Source};
use gds::i18n::Language;
use gds::service::desktop::protocol::chooser;
use gds::service::remote::Address;
use gds::ui::frame::FrameProps;
use gds::ui::picker::directory::{
    DirectoryPicker, DirectoryPickerDialogProps, Entry as DirEntry, Location as DirLocation,
    Page as DirPage,
};
use gds::ui::window::{TitleBarProps, workspace_options};
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, Surface, SurfaceEvent, SurfaceId};
use zgui::prelude::{AnyView, GetUntracked, RwSignal, Set, UnsyncCallback};
use zgui::runtime::try_use_windows;
use zgui::view;
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerButton, Role, Timestamp,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use crate::entities::file::{ViewMode, directory::Entry};
use crate::entities::location::{Location, places::Places, scheme::TagAddress};
use crate::entities::preferences::Preferences;
use crate::entities::tags;
use crate::features::file_operations::PreviewSession;
use crate::features::pick_files;
use crate::pages::workspace::{
    Browser, LaunchOptions,
    navigation::Navigator,
    operations::{Dispatch, RemoteOps},
    panes::{
        Inspection, MenuHost, TerminalDock, inspection::PropertiesWindows,
        status::Kind as StatusKind,
    },
    projection::{Rows, UiState},
    shell::keyboard::Keyboard,
    state::menus::Surface as MenuSurface,
};
use crate::shared::{APP_ID, APP_NAME};

use super::super::a11y::SemanticStore;
use super::super::capture::{CaptureRegistry, write_snapshot_files};
use super::super::driver::{
    COMPACT_HEIGHT, COMPACT_WIDTH, GALLERY_HEIGHT, GALLERY_WIDTH, HeadlessSession, WorkspaceLaunch,
    close_secondary, open_secondary_and_wait, park_pointer, pump_frames, run_headless_workspace,
    send_click, send_click_on, send_click_with_modifiers, send_key, wait_until,
};

struct GalleryCtx<'a> {
    harness: &'a mut Harness<Box<dyn AppHandler>>,
    semantic: &'a mut SemanticStore,
    secondary_semantics: HashMap<SurfaceId, SemanticStore>,
    registry: &'a CaptureRegistry,
    artifacts: &'a Path,
    captured: &'a mut Vec<String>,
    ts: &'a Cell<u64>,
}

impl GalleryCtx<'_> {
    fn snap_primary(&mut self, name: &str) -> Result<()> {
        pump_frames(self.harness);
        self.semantic.ingest_from(self.harness);
        write_snapshot_files(name, self.semantic, self.registry.primary(), self.artifacts)?;
        self.captured.push(name.to_owned());
        Ok(())
    }

    fn snap_surface(&mut self, name: &str, surface: &Arc<OffscreenSurface>) -> Result<()> {
        pump_frames(self.harness);
        let id = Surface::id(surface.as_ref());
        let sec_semantic = self.secondary_semantics.entry(id).or_default();
        sec_semantic.ingest(surface);
        let state = self.registry.state_for(id);
        write_snapshot_files(name, sec_semantic, &state, self.artifacts)?;
        self.captured.push(name.to_owned());
        Ok(())
    }
}

fn bamboo_appearance(mode: ModePreference) -> Appearance {
    Appearance {
        source: Source::Builtin,
        builtin: BuiltinTheme::Bamboo,
        mode,
        content_opacity: 1.0,
        sidebar_opacity: 0.85,
        rounded_corners: false,
    }
}

fn apply_bamboo_mode(browser: &Browser, mode: ModePreference) {
    let appearance = bamboo_appearance(mode);
    browser.edit_preferences(|prefs| {
        prefs.appearance = appearance.clone();
    });
    browser.services().owner.with(|| {
        let _ = Gds::current().appearance().theme().apply(&appearance);
    });
}

fn write_sample_png(path: &Path) -> Result<()> {
    let mut img = image::RgbaImage::new(160, 120);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let r = (48 + (x * 160 / 160)) as u8;
        let g = (118 + (y * 100 / 120)) as u8;
        let b = 96_u8;
        *px = image::Rgba([r, g, b, 255]);
    }
    img.save_with_format(path, image::ImageFormat::Png)
        .with_context(|| format!("write sample PNG {}", path.display()))
}

fn seed_documents(docs: &Path) -> Result<(PathBuf, PathBuf)> {
    let readme_path = docs.join("README.md");
    let arch_path = docs.join("architecture.rs");
    let preview_png = docs.join("preview.png");
    let csv_path = docs.join("metrics-2026.csv");
    let hidden_path = docs.join(".env.example");
    fs::create_dir_all(docs.join("Designs"))?;
    fs::write(
        &readme_path,
        b"# GDS Files\nNative Wayland file manager built on zgui.\n",
    )?;
    fs::write(&arch_path, b"pub fn render_workspace() {}\n")?;
    fs::write(&csv_path, b"page,fps,frame_ms\nbrowser,144,1.2\n")?;
    fs::write(docs.join("release-notes.txt"), b"v0.1.0 release notes\n")?;
    fs::write(&hidden_path, b"GDS_LOG=info\n")?;
    let _ = std::os::unix::fs::symlink(&arch_path, docs.join("arch-link.rs"));
    write_sample_png(&preview_png)?;
    let _ = gds::service::file_tags::write(
        &readme_path,
        &["design".to_owned(), "milestone/v1".to_owned()],
    );
    Ok((readme_path, preview_png))
}

fn install_mock_baloo(bin_dir: &Path, home: &Path) -> Result<tags::Preferences> {
    fs::create_dir_all(bin_dir)?;
    let balooctl = bin_dir.join("balooctl6");
    fs::write(
        &balooctl,
        "#!/bin/sh\necho 'Baloo File Indexer is running'\n",
    )?;
    fs::set_permissions(&balooctl, fs::Permissions::from_mode(0o755))?;

    let docs_dir = home.join("Documents");
    let readme = docs_dir.join("README.md");
    let preview = docs_dir.join("preview.png");
    let kioclient = bin_dir.join("kioclient");
    let script = format!(
        "#!/bin/sh\n\
         if [ \"$1\" = \"ls\" ]; then\n\
           case \"$2\" in\n\
             tags:/milestone) printf 'v1\\nREADME.md\\n' ;;\n\
             tags:/milestone/v1|tags:/design) printf 'README.md\\npreview.png\\n' ;;\n\
             *) printf 'design\\ndocumentation\\nmilestone\\nurgent\\n' ;;\n\
           esac\n\
         elif [ \"$1\" = \"stat\" ]; then\n\
           case \"$2\" in\n\
             *README*md) printf 'LOCAL_PATH            %s\\n' \"{}\" ;;\n\
             *preview*png) printf 'LOCAL_PATH            %s\\n' \"{}\" ;;\n\
             *) printf 'DISPLAY_TYPE          Tag Fragment\\n' ;;\n\
           esac\n\
         fi\n",
        readme.display(),
        preview.display()
    );
    fs::write(&kioclient, script)?;
    fs::set_permissions(&kioclient, fs::Permissions::from_mode(0o755))?;

    Ok(tags::Preferences {
        enabled: true,
        commands: tags::Commands {
            backend: tags::Backend::Baloo,
            control: Some(balooctl),
            kio_client: Some(kioclient),
        },
    })
}

fn open_picker_window(
    harness: &mut Harness<Box<dyn AppHandler>>,
    browser: &Browser,
    title: &'static str,
    start: PathBuf,
    home: PathBuf,
    picker: pick_files::Options,
) -> Result<(Arc<OffscreenSurface>, Rc<RefCell<Option<Browser>>>)> {
    let previews = browser.services().previews.clone();
    let volumes = browser.services().volumes.clone();
    let slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let out = Rc::clone(&slot);
    let surface = open_secondary_and_wait(harness, || {
        browser.services().owner.with(|| {
            if let Some(windows) = try_use_windows() {
                let opts = workspace_options(title, None).with_size(GALLERY_WIDTH, GALLERY_HEIGHT);
                let launch_slot = RefCell::new(Some(LaunchOptions {
                    places: Ok(Places::default()),
                    start,
                    home,
                    picker: Some(picker),
                }));
                let picker_out = Rc::clone(&out);
                windows.open(opts, move || {
                    let _ = Gds::current().appearance().install_window_sheet();
                    let Some(launch) = launch_slot.borrow_mut().take() else {
                        return AnyView::new(view! { box() });
                    };
                    let picker_browser =
                        Browser::new(previews.clone(), launch, volumes.clone(), Rc::new(|_| {}));
                    *picker_out.borrow_mut() = Some(picker_browser.clone());
                    AnyView::new(picker_browser.view())
                });
            }
        });
    })?;
    Ok((surface, slot))
}

fn capture_remote_directory_picker(ctx: &mut GalleryCtx<'_>, browser: &Browser) -> Result<()> {
    let remote_dir_picker_slot: Rc<RefCell<Option<DirectoryPicker>>> = Rc::new(RefCell::new(None));
    let remote_dir_picker_out = Rc::clone(&remote_dir_picker_slot);
    let remote_picker_surface = open_secondary_and_wait(ctx.harness, || {
        browser.services().owner.with(|| {
            if let Some(windows) = try_use_windows() {
                let opts = workspace_options("Remote Directory Picker", None)
                    .with_size(GALLERY_WIDTH, GALLERY_HEIGHT);
                let picker_slot = Rc::clone(&remote_dir_picker_out);
                windows.open(opts, move || {
                    let _ = Gds::current().appearance().install_window_sheet();
                    let loader: gds::ui::picker::directory::Loader = Rc::new(|req| {
                        let path = req.path.unwrap_or_else(|| "/srv/shared/projects".into());
                        Box::pin(async move {
                            Ok(DirPage {
                                location: DirLocation {
                                    path: path.clone(),
                                    label: "projects".into(),
                                },
                                parent: Some("/srv/shared".into()),
                                ancestors: vec![
                                    DirLocation {
                                        path: "/".into(),
                                        label: "/".into(),
                                    },
                                    DirLocation {
                                        path: "/srv".into(),
                                        label: "srv".into(),
                                    },
                                    DirLocation {
                                        path: "/srv/shared".into(),
                                        label: "shared".into(),
                                    },
                                    DirLocation {
                                        path: path.clone(),
                                        label: "projects".into(),
                                    },
                                ],
                                entries: vec![
                                    DirEntry {
                                        location: DirLocation {
                                            path: format!("{path}/assets"),
                                            label: "assets".into(),
                                        },
                                        hidden: false,
                                    },
                                    DirEntry {
                                        location: DirLocation {
                                            path: format!("{path}/backups"),
                                            label: "backups".into(),
                                        },
                                        hidden: false,
                                    },
                                    DirEntry {
                                        location: DirLocation {
                                            path: format!("{path}/docs"),
                                            label: "docs".into(),
                                        },
                                        hidden: false,
                                    },
                                    DirEntry {
                                        location: DirLocation {
                                            path: format!("{path}/releases"),
                                            label: "releases".into(),
                                        },
                                        hidden: false,
                                    },
                                ],
                                next_cursor: None,
                            })
                        })
                    });
                    let dir_picker = DirectoryPicker::with_path(loader, "/srv/shared/projects");
                    *picker_slot.borrow_mut() = Some(dir_picker.clone());
                    let open_sig = RwSignal::new_local(true);
                    view! {
                        Frame(without_sidebar = true) {
                            TitleBar(title = "sftp://files.gandesktop.org/srv/shared")
                            box(
                                style:flex = "1 1 0%",
                                style:background-color = "var(--gds-content-bg, var(--gds-content))"
                            ) {
                                DirectoryPickerDialog(
                                    open = open_sig,
                                    picker = dir_picker,
                                    on_select = UnsyncCallback::new(|_| {}),
                                )
                            }
                        }
                    }
                });
            }
        });
    })?;
    if let Some(ref picker) = *remote_dir_picker_slot.borrow() {
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |_| {
            !picker.rows().get_untracked().is_empty()
        });
        picker.select_row(0);
        pump_frames(ctx.harness);
    }
    ctx.snap_surface("18-dialog-remote-directory-picker", &remote_picker_surface)?;
    close_secondary(ctx.harness, &remote_picker_surface);
    Ok(())
}

fn gallery_artifacts_dir() -> Result<PathBuf> {
    let artifacts = match std::env::var_os("GDS_E2E_ARTIFACTS") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => std::env::temp_dir().join("gds-gallery-baseline"),
    };
    fs::create_dir_all(&artifacts)?;
    Ok(artifacts)
}

pub(in super::super) fn reexec_gallery_sandbox() -> Result<bool> {
    // Re-exec inside a hermetic temporary HOME/XDG sandbox so Preferences, Trash, and
    // BaseDirs never touch the caller's real desktop environment.
    if std::env::var_os("GDS_E2E_GALLERY_SANDBOXED").is_some() {
        return Ok(false);
    }
    let artifacts = gallery_artifacts_dir()?;
    let sandbox = tempfile::Builder::new()
        .prefix("gds-gallery-sandbox-")
        .tempdir()
        .context("create temporary gallery sandbox")?;
    let home = sandbox.path().join("home");
    let runtime = sandbox.path().join("runtime");
    fs::create_dir_all(home.join(".config/gds/app/files"))?;
    fs::create_dir_all(home.join(".local/share"))?;
    fs::create_dir_all(home.join(".local/state"))?;
    fs::create_dir_all(home.join(".cache"))?;
    fs::create_dir_all(&runtime)?;
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))?;

    let exe = std::env::current_exe().context("resolve current gds-files binary")?;
    let status = std::process::Command::new(exe)
        .env_remove("XDG_CURRENT_DESKTOP")
        .env_remove("NIRI_SOCKET")
        .env_remove("SWAYSOCK")
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .env("GDS_E2E_MODE", "gallery")
        .env("GDS_E2E_GALLERY_SANDBOXED", "1")
        .env("GDS_E2E_ARTIFACTS", &artifacts)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .status()
        .context("spawn sandboxed gallery child process")?;
    ensure!(
        status.success(),
        "sandboxed gallery process exited with {status}"
    );
    Ok(true)
}

pub(in super::super) fn execute_gallery(
    mount: impl FnOnce() -> Gds + 'static,
    previews: PreviewSession,
) -> Result<()> {
    let artifacts = gallery_artifacts_dir()?;

    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("sandbox HOME missing")?;
    for folder in ["Desktop", "Documents", "Downloads", "Github", "Pictures"] {
        fs::create_dir_all(home.join(folder))?;
    }
    let _ = std::os::unix::fs::symlink(home.join("Documents"), home.join("Docs-Shortcut"));
    let tag_prefs = install_mock_baloo(&home.join(".local/bin"), &home)?;

    gds::ui::logs::init(gds::ui::logs::Options {
        app_id: Some(APP_ID.into()),
        app_name: APP_NAME.into(),
        ignored_contexts: &["GdsTerminal", "Input", "textarea", "input"],
    });

    let launch = WorkspaceLaunch {
        width: GALLERY_WIDTH,
        height: GALLERY_HEIGHT,
        start_dir: home.clone(),
        home_dir: home.clone(),
        preferences: Preferences {
            language: Some(Language::English),
            animations_enabled: Some(false),
            appearance: bamboo_appearance(ModePreference::Light),
            ..Preferences::default()
        },
        build_context: "build headless Files gallery application",
        harness_error: "zgui gallery harness failed",
        after_context: Some(Box::new(|| {
            tracing::info!("Gallery session initialized on real zgui headless harness");
            tracing::debug!(
                target: "gds_files::gallery",
                "Prepared Bamboo Light/Dark palettes"
            );
            tracing::warn!(
                target: "gds::storage",
                "Running inside isolated gallery sandbox"
            );
        })),
    };

    run_headless_workspace(launch, mount, previews, |session| {
        let HeadlessSession {
            harness,
            browser,
            registry,
        } = session;
        let ts = Cell::new(100_u64);
        let mut semantic = SemanticStore::default();
        let mut captured = Vec::new();
        let mut ctx = GalleryCtx {
            harness,
            semantic: &mut semantic,
            secondary_semantics: HashMap::new(),
            registry,
            artifacts: &artifacts,
            captured: &mut captured,
            ts: &ts,
        };

        // Wait for initial Home listing (Desktop, Documents, Downloads, Github, Pictures).
        ensure!(
            wait_until(ctx.harness, Duration::from_secs(4), |h| {
                ctx.semantic.ingest_from(h);
                ctx.registry.primary().borrow().frames() > 0
                    && ctx.semantic.find_entry_center("Desktop").is_some()
                    && ctx.semantic.find_entry_center("Pictures").is_some()
            }),
            "gallery 01: Home folder entries did not render"
        );

        // 01: Browser list in Light Bamboo, 1 row selected in pointer mode.
        let desktop_pos = ctx
            .semantic
            .find_entry_center("Desktop")
            .context("gallery 01: Desktop row missing")?;
        send_click(ctx.harness, desktop_pos, PointerButton::Primary, ctx.ts);
        park_pointer(ctx.harness, ctx.ts);
        ctx.snap_primary("01-browser-list-light")?;

        // 02: Browser list keyboard focus mode (0 rows selected, Alt+Space focuses content).
        browser.update_selection(|state| {
            let view = state.tab_mut().navigation.view_mut();
            view.selection.clear();
            view.anchor = None;
            view.cursor = None;
        });
        send_key(
            ctx.harness,
            KeyEvent::named(NamedKey::Space, PhysicalKey::Code(KeyCode::Space)),
            Modifiers::ALT,
            ctx.ts,
        );
        ctx.snap_primary("02-browser-list-keyboard-focus")?;

        // 03: Browser list in Dark Bamboo (advance timestamp past double-click window),
        // selecting both Desktop and symlink Docs-Shortcut to verify multi-row 36px pills
        // and selected symlink corner badge without any gray panel circle.
        ctx.ts.set(ctx.ts.get() + 1_000);
        apply_bamboo_mode(&browser, ModePreference::Dark);
        send_click(ctx.harness, desktop_pos, PointerButton::Primary, ctx.ts);
        ctx.semantic.ingest_from(ctx.harness);
        if let Some(shortcut_pos) = ctx.semantic.find_entry_center("Docs-Shortcut") {
            send_click_with_modifiers(
                ctx.harness,
                shortcut_pos,
                PointerButton::Primary,
                Modifiers::CONTROL,
                ctx.ts,
            );
        }
        park_pointer(ctx.harness, ctx.ts);
        ctx.snap_primary("03-browser-list-dark")?;

        // Seed rich Documents contents for Grid, Details, Properties, Tags, Permissions, Picker.
        apply_bamboo_mode(&browser, ModePreference::Light);
        let docs = home.join("Documents");
        let (readme_path, preview_png) = seed_documents(&docs)?;

        // 04: Browser Grid view (Light + Dark).
        Navigator(&browser).open(Location::from(&docs));
        ensure!(
            wait_until(ctx.harness, Duration::from_secs(3), |h| {
                ctx.semantic.ingest_from(h);
                ctx.semantic.find_entry_center("preview.png").is_some()
            }),
            "gallery 04: Documents entries did not render"
        );
        Navigator(&browser).toggle_view();
        let preview_source = Entry::inspect(&preview_png)?.inspection_source();
        ensure!(
            wait_until(ctx.harness, Duration::from_secs(3), |h| {
                ctx.semantic.ingest_from(h);
                browser.read_untracked(|state| state.tab().mode == ViewMode::Grid)
                    && browser
                        .inspections()
                        .cache()
                        .peek(&preview_source)
                        .is_some_and(|snapshot| {
                            matches!(
                                snapshot.thumbnail,
                                gds::ui::file_inspection::State::Ready(_)
                            )
                        })
                    && ctx.semantic.find_entry_center("preview.png").is_some()
            }),
            "gallery 04: grid thumbnail did not become ready"
        );
        let pos = ctx
            .semantic
            .find_entry_center("preview.png")
            .context("gallery 04: preview tile missing")?;
        send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
        park_pointer(ctx.harness, ctx.ts);
        ctx.snap_primary("04-browser-grid")?;
        apply_bamboo_mode(&browser, ModePreference::Dark);
        ctx.snap_primary("04b-browser-grid-dark")?;
        apply_bamboo_mode(&browser, ModePreference::Light);
        Navigator(&browser).toggle_view();
        pump_frames(ctx.harness);

        // 05: Compact responsive mode (860x640) + collapsed icon-rail sidebar.
        ctx.harness
            .deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(COMPACT_WIDTH),
                DevicePx(COMPACT_HEIGHT),
            )));
        browser.sidebar().open.set(false);
        ctx.snap_primary("05-browser-compact-collapsed")?;
        browser.sidebar().open.set(true);
        apply_bamboo_mode(&browser, ModePreference::Dark);
        ctx.snap_primary("05b-browser-compact-expanded-dark")?;
        apply_bamboo_mode(&browser, ModePreference::Light);
        ctx.harness
            .deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(GALLERY_WIDTH),
                DevicePx(GALLERY_HEIGHT),
            )));
        pump_frames(ctx.harness);
        browser.sidebar().open.set(false);
        ctx.snap_primary("05c-browser-desktop-collapsed-rail")?;
        browser.sidebar().open.set(true);
        pump_frames(ctx.harness);

        // 06: Recent page.
        browser.update(|state| {
            state.places.record(Location::from(&docs));
            state
                .places
                .record(Location::from(home.join("Docs-Shortcut")));
            state.places.record(Location::from(home.join("Pictures")));
            state.places.record(Location::from(home.join("Downloads")));
        });
        Navigator(&browser).open(Location::Recent);
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.find_entry_center("Documents").is_some()
        });
        if let Some(pos) = ctx.semantic.find_entry_center("Documents") {
            send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
            park_pointer(ctx.harness, ctx.ts);
        }
        ctx.snap_primary("06-page-recent")?;

        // 07: Favorites page.
        browser.update(|state| {
            state.places.set_favorite(Location::from(&docs), true);
            state
                .places
                .set_favorite(Location::from(home.join("Github")), true);
            state
                .places
                .set_favorite(Location::from(home.join("Pictures")), true);
        });
        Navigator(&browser).open(Location::Favorites);
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.find_entry_center("Documents").is_some()
        });
        if let Some(pos) = ctx.semantic.find_entry_center("Documents") {
            send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
            park_pointer(ctx.harness, ctx.ts);
        }
        ctx.snap_primary("07-page-favorites")?;

        // 08: Volumes page.
        Navigator(&browser).open(Location::Volumes);
        std::thread::sleep(Duration::from_millis(150));
        ctx.snap_primary("08-page-volumes")?;

        // 09: Network page + Connect Server dialog.
        if let Ok(sftp_addr) = Address::parse("sftp://atlas@files.gandesktop.org:22/srv/shared") {
            browser.update(|state| {
                state.places.set_remote_favorite(sftp_addr, true);
            });
        }
        if let Ok(smb_addr) = Address::parse("smb://atlas@nas.office.internal:445/media/archive") {
            browser.update(|state| {
                state.places.set_remote_favorite(smb_addr, true);
            });
        }
        Navigator(&browser).open(Location::Network);
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |_| {
            browser.read_untracked(|state| {
                matches!(
                    state.tab().contents,
                    crate::pages::workspace::state::model::Contents::Network { .. }
                )
            })
        });
        ctx.snap_primary("09a-page-network")?;
        RemoteOps(&browser).connect_server();
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.has_role(Role::Dialog)
        });
        ctx.snap_primary("09b-dialog-connect-protocols")?;
        if let Some(sftp_btn) = ctx.semantic.find_button_center("SFTP") {
            send_click(ctx.harness, sftp_btn, PointerButton::Primary, ctx.ts);
        }
        ctx.snap_primary("09-page-network-and-connect-dialog")?;
        browser.services().connector.cancel();
        browser.chrome().notice.set(None);
        pump_frames(ctx.harness);

        // 10: Trash page with real trashed items inside sandbox XDG_DATA_HOME/Trash.
        let trashed_file = docs.join("deprecated-draft.md");
        let trashed_dir = docs.join("Archive-2025");
        fs::write(&trashed_file, b"draft content\n")?;
        fs::create_dir_all(&trashed_dir)?;
        let _ = trash::delete_all([&trashed_file, &trashed_dir]);
        Navigator(&browser).open(Location::Trash);
        let _ = wait_until(ctx.harness, Duration::from_secs(3), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic
                .find_entry_center("deprecated-draft.md")
                .is_some()
        });
        if let Some(pos) = ctx.semantic.find_entry_center("deprecated-draft.md") {
            send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
            park_pointer(ctx.harness, ctx.ts);
        }
        ctx.snap_primary("10-page-trash")?;

        // 11: Tags catalogue page.
        browser.edit_preferences(|prefs| {
            prefs.tags = tag_prefs.clone();
        });
        pump_frames(ctx.harness);
        let root_tags = TagAddress::new("")
            .map_err(|err| anyhow::anyhow!("invalid root tag address: {err:?}"))?;
        Navigator(&browser).open(Location::Tags(root_tags));
        let _ = wait_until(ctx.harness, Duration::from_secs(3), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.find_entry_center("design").is_some()
        });
        ctx.snap_primary("11-page-tags-catalogue")?;

        let nested_tag = TagAddress::new("milestone/v1")
            .map_err(|err| anyhow::anyhow!("invalid nested tag address: {err:?}"))?;
        Navigator(&browser).open(Location::Tags(nested_tag));
        let _ = wait_until(ctx.harness, Duration::from_secs(3), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.find_entry_center("README.md").is_some()
        });
        ctx.snap_primary("11b-page-tags-items")?;

        // 12: Tag Editor dialog + Destructive Confirm 5-item preview dialog.
        Navigator(&browser).open(Location::from(&docs));
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.find_entry_center("README.md").is_some()
        });
        Inspection(&browser).edit_tags(readme_path.clone());
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.has_role(Role::Dialog)
        });
        std::thread::sleep(Duration::from_millis(80));
        ctx.snap_primary("12-dialog-tag-editor")?;
        send_key(
            ctx.harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
            ctx.ts,
        );

        Keyboard(&browser).select_all();
        pump_frames(ctx.harness);
        Dispatch(&browser).delete(true);
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.has_role(Role::Dialog)
        });
        ctx.snap_primary("12b-dialog-destructive-confirm")?;
        browser.cancel_prompt();
        browser.update_selection(|state| {
            let view = state.tab_mut().navigation.view_mut();
            view.selection.clear();
            view.anchor = None;
            view.cursor = None;
        });
        pump_frames(ctx.harness);

        // 13: Details panel + embedded Terminal dock (Light & Dark).
        ctx.semantic.ingest_from(ctx.harness);
        if let Some(pos) = ctx.semantic.find_entry_center("preview.png") {
            send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
            park_pointer(ctx.harness, ctx.ts);
        }
        browser.chrome().details.set(true);
        TerminalDock(&browser).toggle_terminal();
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(40));
            pump_frames(ctx.harness);
        }
        ctx.snap_primary("13-details-and-terminal-dock")?;
        browser.chrome().details.set(false);
        pump_frames(ctx.harness);
        ctx.semantic.ingest_from(ctx.harness);
        if let Some(pos) = ctx.semantic.find_entry_center("README.md") {
            send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
            park_pointer(ctx.harness, ctx.ts);
        }
        apply_bamboo_mode(&browser, ModePreference::Dark);
        browser.chrome().details.set(true);
        ctx.snap_primary("13b-details-and-terminal-dark")?;
        browser.chrome().details.set(false);
        TerminalDock(&browser).toggle_terminal();
        apply_bamboo_mode(&browser, ModePreference::Light);
        pump_frames(ctx.harness);

        // 14: Standalone Properties window (460x620 secondary surface).
        let props_path = preview_png.clone();
        let properties = PropertiesWindows::default();
        let props_surface = open_secondary_and_wait(ctx.harness, || {
            browser.services().owner.with(|| {
                properties.open(vec![props_path], "");
            });
        })?;
        std::thread::sleep(Duration::from_millis(160));
        ctx.snap_surface("14-window-properties", &props_surface)?;
        close_secondary(ctx.harness, &props_surface);

        // 15: Permissions dialog + 15b: Basic properties tab (default).
        let readme_entry = Entry::inspect(&readme_path)
            .map_err(|err| anyhow::anyhow!("inspect README.md: {err}"))?;
        Inspection(&browser).edit_permissions(readme_entry.clone());
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.has_role(Role::Dialog)
        });
        ctx.snap_primary("15-dialog-permissions")?;
        send_key(
            ctx.harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
            ctx.ts,
        );
        let _ = wait_until(ctx.harness, Duration::from_secs(1), |h| {
            ctx.semantic.ingest_from(h);
            !ctx.semantic.has_role(Role::Dialog)
        });

        Inspection(&browser).edit_item_properties(readme_entry, None);
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.has_role(Role::Dialog)
        });
        std::thread::sleep(Duration::from_millis(80));
        pump_frames(ctx.harness);
        ctx.snap_primary("15b-dialog-properties-basic")?;
        send_key(
            ctx.harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
            ctx.ts,
        );

        // 16: Settings Center — render every available Settings category page.
        UiState(&browser).show_settings();
        pump_frames(ctx.harness);
        let settings_shots: [&str; 6] = [
            "16a-settings-general",
            "16b-settings-appearance",
            "16c-settings-files",
            "16d-settings-terminal",
            "16e-settings-extensions",
            "16f-settings-performance",
        ];
        for (idx, shot_name) in settings_shots.into_iter().enumerate() {
            if idx > 0 {
                browser.chrome().settings.cycle_page(false);
            }
            std::thread::sleep(Duration::from_millis(60));
            ctx.snap_primary(shot_name)?;
            if idx == 0 {
                ctx.snap_primary("16-settings-pages")?;
            }
            if idx == 1 {
                apply_bamboo_mode(&browser, ModePreference::Dark);
                ctx.snap_primary("16b-settings-appearance-dark")?;
                apply_bamboo_mode(&browser, ModePreference::Light);
            }
        }
        ctx.semantic.ingest_from(ctx.harness);
        if let Some(unlock_btn) = ctx
            .semantic
            .find_button_center("I understand, enable editing")
        {
            send_click(ctx.harness, unlock_btn, PointerButton::Primary, ctx.ts);
            ctx.snap_primary("16g-settings-performance-unlocked")?;
        }
        browser.show_files();
        pump_frames(ctx.harness);

        // 17: FileChooser Open & Save windows at 1280x800.
        let open_req = chooser::Request {
            app_id: APP_ID.into(),
            title: "Open Document".into(),
            parent_window: String::new(),
            modal: true,
            accept_label: None,
            mode: chooser::Mode::Open {
                directory: false,
                multiple: true,
            },
            current_folder: None,
            current_file: None,
            filters: vec![
                chooser::Filter {
                    label: "Images & Markdown".into(),
                    patterns: vec![
                        chooser::Pattern::Glob("*.png".into()),
                        chooser::Pattern::Glob("*.md".into()),
                    ],
                },
                chooser::Filter {
                    label: "All Files".into(),
                    patterns: vec![chooser::Pattern::Glob("*".into())],
                },
            ],
            current_filter: None,
            choices: Vec::new(),
        };
        let open_opts =
            pick_files::Options::from_request(open_req).context("build Open picker options")?;
        let (open_picker_surface, _) = open_picker_window(
            ctx.harness,
            &browser,
            "Open Document",
            docs.clone(),
            home.clone(),
            open_opts,
        )?;
        std::thread::sleep(Duration::from_millis(120));
        ctx.snap_surface("17a-picker-open", &open_picker_surface)?;
        close_secondary(ctx.harness, &open_picker_surface);

        let save_req = chooser::Request {
            app_id: APP_ID.into(),
            title: "Save Export".into(),
            parent_window: String::new(),
            modal: true,
            accept_label: None,
            mode: chooser::Mode::Save {
                name: "quarterly-report.md".into(),
            },
            current_folder: None,
            current_file: None,
            filters: vec![
                chooser::Filter {
                    label: "Markdown (*.md)".into(),
                    patterns: vec![chooser::Pattern::Glob("*.md".into())],
                },
                chooser::Filter {
                    label: "All Files".into(),
                    patterns: vec![chooser::Pattern::Glob("*".into())],
                },
            ],
            current_filter: None,
            choices: Vec::new(),
        };
        let save_opts =
            pick_files::Options::from_request(save_req).context("build Save picker options")?;
        let (save_picker_surface, save_picker_browser) = open_picker_window(
            ctx.harness,
            &browser,
            "Save Export",
            docs.clone(),
            home.clone(),
            save_opts,
        )?;
        std::thread::sleep(Duration::from_millis(120));
        ctx.snap_surface("17-picker-open-and-save", &save_picker_surface)?;
        if let Some(ref picker_b) = *save_picker_browser.borrow()
            && let Ok(remote_addr) =
                Address::parse("sftp://atlas@files.gandesktop.org:22/srv/shared")
        {
            picker_b.update(|state| {
                state.places.set_remote_favorite(remote_addr.clone(), true);
            });
            Navigator(picker_b).open(Location::Network);
            pump_frames(ctx.harness);
            Navigator(picker_b).open(Location::Remote(remote_addr));
            pump_frames(ctx.harness);
            ctx.snap_surface("18b-picker-remote-local-notice", &save_picker_surface)?;
        }
        close_secondary(ctx.harness, &save_picker_surface);

        // 18: Remote Directory Picker modal dialog (`DirectoryPickerDialog`).
        capture_remote_directory_picker(&mut ctx, &browser)?;

        // 19: Application menu, file context menu, column config dialog, status popover.
        Navigator(&browser).open(Location::from(&docs));
        let _ = wait_until(ctx.harness, Duration::from_secs(2), |h| {
            ctx.semantic.ingest_from(h);
            ctx.semantic.find_entry_center("README.md").is_some()
        });
        if let Some(pos) = ctx.semantic.find_entry_center("README.md") {
            send_click(ctx.harness, pos, PointerButton::Primary, ctx.ts);
            park_pointer(ctx.harness, ctx.ts);
        }
        send_key(
            ctx.harness,
            KeyEvent::character("c"),
            Modifiers::CONTROL,
            ctx.ts,
        );
        browser.services().clipboard.refresh();
        send_key(
            ctx.harness,
            KeyEvent::character("X"),
            Modifiers::ALT | Modifiers::SHIFT,
            ctx.ts,
        );
        send_click(
            ctx.harness,
            Point::new(CssPx(980.0), CssPx(6.0)),
            PointerButton::Primary,
            ctx.ts,
        );
        park_pointer(ctx.harness, ctx.ts);

        MenuHost(&browser).show_app_menu();
        ctx.snap_primary("19a-menu-application")?;
        browser.services().menus.close();
        pump_frames(ctx.harness);

        MenuHost(&browser).show_context_menu();
        ctx.snap_primary("19-menus-and-status-popovers")?;
        browser.services().menus.close();
        pump_frames(ctx.harness);

        Rows(&browser).configure_columns();
        ctx.snap_primary("19c-dialog-column-config")?;
        browser.services().menus.close();
        pump_frames(ctx.harness);

        browser
            .services()
            .menus
            .surface
            .set(MenuSurface::Status(StatusKind::Selection));
        ctx.snap_primary("19d-popover-status-selection")?;
        browser.services().menus.close();
        pump_frames(ctx.harness);

        let _ = browser.begin_background_task("files", "Copying 12 items");
        browser.set_background_task_detail("files", Some("preview.png".into()));
        let _ = browser.begin_background_task("remote-task-1", "Uploading to files.gandesktop.org");
        browser.set_background_task_detail(
            "remote-task-1",
            Some("4 · 18.4 MB · release-notes.txt".into()),
        );
        browser
            .services()
            .menus
            .surface
            .set(MenuSurface::Status(StatusKind::Tasks));
        ctx.snap_primary("19e-popover-status-tasks")?;
        browser.services().menus.close();
        let _ = browser.finish_background_task("files");
        let _ = browser.finish_background_task("remote-task-1");
        pump_frames(ctx.harness);

        // 20: Overlays — About dialog, Help page, Keytips + Toast notifications.
        MenuHost(&browser).show_about();
        ctx.snap_primary("20a-dialog-about")?;
        browser.cancel_prompt();
        pump_frames(ctx.harness);

        MenuHost(&browser).show_help();
        ctx.snap_primary("20b-page-help")?;
        browser.show_files();
        pump_frames(ctx.harness);

        browser.services().owner.with(|| {
            gds::ui::feedback::notifications::success("Copied 2 items to Documents");
            gds::ui::feedback::notifications::info("Indexed 4 workspace tags");
        });
        pump_frames(ctx.harness);
        let alt_down_ts = Timestamp::from_origin(Duration::from_millis(ctx.ts.get()));
        ctx.ts.set(ctx.ts.get() + 200);
        ctx.harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::ALT,
            timestamp: alt_down_ts,
        });
        pump_frames(ctx.harness);
        ctx.snap_primary("20-overlays-about-help-keytips-notifications")?;
        ctx.harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Alt, PhysicalKey::Code(KeyCode::AltLeft)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ctx.ts.get())),
        });
        send_key(
            ctx.harness,
            KeyEvent::character("X"),
            Modifiers::ALT | Modifiers::SHIFT,
            ctx.ts,
        );
        let ctrl_down_ts = Timestamp::from_origin(Duration::from_millis(ctx.ts.get() + 40));
        ctx.ts.set(ctx.ts.get() + 240);
        ctx.harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
            modifiers: Modifiers::CONTROL,
            timestamp: ctrl_down_ts,
        });
        pump_frames(ctx.harness);
        ctx.snap_primary("20c-overlays-ctrl-keytips")?;
        ctx.harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(ctx.ts.get())),
        });
        send_key(
            ctx.harness,
            KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            Modifiers::NONE,
            ctx.ts,
        );

        // 21: Secondary Logs & Tasks diagnostic window (`gds::ui::logs::open`).
        let logs_surface = open_secondary_and_wait(ctx.harness, || {
            browser.services().owner.with(|| {
                gds::ui::logs::open();
            });
        })?;
        let logs_id = Surface::id(logs_surface.as_ref());
        std::thread::sleep(Duration::from_millis(100));
        pump_frames(ctx.harness);
        // Select the first log row (y = 148..170) so the detail pane mounts.
        send_click_on(
            ctx.harness,
            logs_id,
            Point::new(CssPx(320.0), CssPx(160.0)),
            PointerButton::Primary,
            ctx.ts,
        );
        ctx.snap_surface("21-window-logs-and-tasks", &logs_surface)?;

        // Switch to the Tasks tab (bounds [69..113, 53..92]) and capture live TaskManagerView.
        send_click_on(
            ctx.harness,
            logs_id,
            Point::new(CssPx(90.0), CssPx(72.0)),
            PointerButton::Primary,
            ctx.ts,
        );
        ctx.snap_surface("21b-window-tasks-tab", &logs_surface)?;
        close_secondary(ctx.harness, &logs_surface);

        let primary_guard = ctx.registry.primary().borrow();
        let mut summary = format!(
            "PASS gallery\nrenderer={}\ncount={}\nartifacts={}\n",
            primary_guard.backend_label(),
            ctx.captured.len(),
            artifacts.display()
        );
        for item in ctx.captured.iter() {
            let _ = writeln!(summary, "shot={item}");
        }
        fs::write(artifacts.join("gallery-passed.txt"), summary)?;
        Ok(())
    })
}
