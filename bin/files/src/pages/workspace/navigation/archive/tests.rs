use std::{
    cell::RefCell,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use flate2::{Compression, GzBuilder};
use gds::{
    app::Gds,
    i18n::Language,
    service::{
        archive::{ArchiveAddress, ArchiveFormat, CreateOptions, WriteFormat, create_archive},
        desktop::mime_apps::DefaultApp,
        task_manager::Supervisor,
    },
};
use tokio_util::sync::CancellationToken;
use zgui::{
    app::Fonts,
    geom::{DevicePx, Size},
    platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
    prelude::GetUntracked,
    runtime::AppError,
};
use zgui_platform_headless::Harness;

use super::{ArchivePromptCancelAction, apply_archive_password_cancelled};
use crate::{
    entities::{
        file::{
            directory::{Entry, EntryDetails, EntryKind, MimeCatalog, ReadOptions},
            sorting::{Direction, Key},
        },
        location::{Location, places::Places, volumes},
        preferences,
    },
    features::pick_files,
    pages::workspace::{
        navigation::Navigator,
        operations::{ArchiveOpenDecision, decide_archive_open},
        projection::Rows,
        shell::{Browser, view::tests::wait_for_ui},
        state::{
            LaunchOptions,
            model::{Contents, Prompt, Row, Tab},
        },
    },
    shared::{DESKTOP_ENTRY_ID, i18n as files_i18n},
};

#[derive(Default)]
struct Sink {
    atlas: zgui::atlas::MemorySink,
    target: Option<zgui::render::RenderTarget>,
}

impl zgui::render::Renderer for Sink {
    fn capabilities(&self) -> zgui::render::RenderCapabilities {
        zgui::render::RenderCapabilities::MINIMAL
    }
    fn configure(&mut self, target: zgui::render::RenderTarget) {
        self.target = Some(target);
    }
    fn target(&self) -> Option<zgui::render::RenderTarget> {
        self.target
    }
    fn register_external(
        &mut self,
        _: zgui::render::ExternalTexture,
    ) -> zgui::render::TextureHandle {
        zgui::render::TextureHandle(0)
    }
    fn release_external(&mut self, _: zgui::render::TextureHandle) {}
    fn memory(&self) -> zgui::render::MemoryReport {
        zgui::render::MemoryReport::default()
    }
    fn draw(
        &mut self,
        _: &zgui::scene::Scene,
        _: &zgui::bits::DamageSet,
    ) -> zgui::render::FrameOutcome {
        zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
    }
    fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
        &mut self.atlas
    }
}

fn with_browser(
    start: PathBuf,
    picker: Option<pick_files::Options>,
    test: impl FnOnce(&mut Harness<Box<dyn AppHandler>>, &Browser) + 'static,
) {
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let home = start.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1100.0),
            DevicePx(700.0),
        )));
        let browser = browser_slot.borrow().clone().expect("browser constructed");
        wait_for_ui(&mut harness, "initial directory loaded", |_| {
            browser.read_untracked(|state| !state.tab().navigation.is_loading())
        });
        test(&mut harness, &browser);
        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(1100.0, 700.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = MimeCatalog::install_fixture(Gds::install(scope.clone()));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: home.clone(),
                    picker: picker.clone(),
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("headless archive browser harness");
    supervisor.shutdown();
}

fn create_sample_sources(dir: &Path) -> (PathBuf, PathBuf) {
    let root = dir.join("payload");
    let docs = root.join("docs");
    fs::create_dir_all(&docs).expect("create docs dir");
    let readme = root.join("readme.txt");
    let hidden = root.join(".hidden");
    let notes = docs.join("notes.txt");
    let big = root.join("big.bin");
    fs::write(&readme, b"hello zip").expect("write readme");
    fs::write(&hidden, b"secret dotfile").expect("write hidden");
    fs::write(&notes, b"nested note").expect("write notes");
    fs::write(&big, vec![b'x'; 2048]).expect("write big");
    (root, readme)
}

fn build_archive(sources: &[PathBuf], dest: &Path, options: CreateOptions) {
    let cancel = CancellationToken::new();
    create_archive(sources, dest, &options, &cancel, None).expect("create archive fixture");
}

fn build_single_gz(dest: &Path, inner_name: &str, content: &[u8]) {
    let file = fs::File::create(dest).expect("create gz file");
    let mut encoder = GzBuilder::new()
        .filename(inner_name)
        .write(file, Compression::fast());
    encoder.write_all(content).expect("write gz body");
    encoder.finish().expect("finish gz");
}

#[test]
fn decide_archive_open_respects_format_and_explicit_default_app() {
    assert_eq!(
        decide_archive_open(
            Some(ArchiveFormat::Zip),
            &DefaultApp::None,
            DESKTOP_ENTRY_ID
        ),
        ArchiveOpenDecision::BrowseInFiles
    );
    assert_eq!(
        decide_archive_open(
            Some(ArchiveFormat::Zip),
            &DefaultApp::Explicit(DESKTOP_ENTRY_ID.to_owned()),
            DESKTOP_ENTRY_ID,
        ),
        ArchiveOpenDecision::BrowseInFiles
    );
    assert_eq!(
        decide_archive_open(
            Some(ArchiveFormat::Zip),
            &DefaultApp::Explicit("org.kde.ark.desktop".to_owned()),
            DESKTOP_ENTRY_ID,
        ),
        ArchiveOpenDecision::OpenExternal
    );
    assert_eq!(
        decide_archive_open(None, &DefaultApp::None, DESKTOP_ENTRY_ID),
        ArchiveOpenDecision::OpenExternal
    );
}

#[test]
fn password_cancel_ignores_stale_requests_and_falls_back_to_host_parent_when_unopened() {
    let places = Places::default();
    let local_dir = PathBuf::from("/tmp/host-folder");
    let local_loc = Location::from(local_dir.as_path());
    let archive_a = Location::Archive(ArchiveAddress::root("/tmp/host-folder/a.7z"));
    let archive_b = Location::Archive(ArchiveAddress::root("/tmp/host-folder/b.7z"));

    let mut tab = Tab::new(1, local_loc.clone(), &places, false);
    tab.rows = vec![Row::File(Entry::new(
        local_dir.join("stay.txt"),
        "stay.txt".into(),
        EntryKind::File,
        Some(4),
        None,
        EntryDetails::default(),
    ))];

    let req_a = tab
        .navigation
        .prepare_open(archive_a.clone(), None, ReadOptions::default());
    tab.set_awaiting_password(req_a.id());
    let req_b = tab
        .navigation
        .prepare_open(archive_b, None, ReadOptions::default());
    tab.set_awaiting_password(req_b.id());

    assert_eq!(
        apply_archive_password_cancelled(&mut tab, &req_a),
        ArchivePromptCancelAction::Stale
    );
    assert!(tab.has_active_load());

    assert_eq!(
        apply_archive_password_cancelled(&mut tab, &req_b),
        ArchivePromptCancelAction::Cancelled
    );
    assert_eq!(tab.navigation.location(), &local_loc);
    assert!(matches!(tab.contents, Contents::Directory));

    let mut fresh_archive = Tab::new(2, archive_a, &places, false);
    assert!(matches!(fresh_archive.contents, Contents::EmptyArchive));
    let req_fresh = fresh_archive
        .navigation
        .prepare_initial(None, ReadOptions::default(), true);
    fresh_archive.set_awaiting_password(req_fresh.id());
    assert_eq!(
        apply_archive_password_cancelled(&mut fresh_archive, &req_fresh),
        ArchivePromptCancelAction::FallbackHostParent(local_loc)
    );
}

#[test]
fn headless_browse_zip_tar_gz_single_gz_encrypted_and_picker_guard() {
    let temp = tempfile::tempdir().expect("tempdir");
    let host_dir = temp.path().join("host");
    fs::create_dir_all(&host_dir).expect("create host dir");
    let (payload, readme) = create_sample_sources(temp.path());

    let zip_path = host_dir.join("sample.zip");
    build_archive(
        std::slice::from_ref(&payload),
        &zip_path,
        CreateOptions::default(),
    );

    let tar_gz_path = host_dir.join("sample.tar.gz");
    build_archive(
        &[payload],
        &tar_gz_path,
        CreateOptions {
            format: WriteFormat::TarGz,
            ..CreateOptions::default()
        },
    );

    let gz_path = host_dir.join("single.log.gz");
    build_single_gz(&gz_path, "single.log", b"single stream payload");

    let enc_7z_path = host_dir.join("secret.7z");
    build_archive(
        std::slice::from_ref(&readme),
        &enc_7z_path,
        CreateOptions {
            format: WriteFormat::SevenZ,
            password: Some("s3cr3t!".to_owned()),
            encrypt_filenames: true,
            ..CreateOptions::default()
        },
    );

    let host_for_test = host_dir.clone();
    with_browser(host_dir, None, move |harness, browser| {
        let nav = Navigator(browser);

        // 1. Open ZIP -> enters virtual root showing `payload`.
        let zip_root = ArchiveAddress::root(&zip_path);
        nav.open(Location::Archive(zip_root.clone()));
        wait_for_ui(harness, "zip root loaded", |_| {
            browser.read_untracked(|s| {
                matches!(s.tab().contents, Contents::Archive { .. })
                    && !s.tab().navigation.is_loading()
            })
        });
        let root_labels: Vec<String> =
            browser.read_untracked(|s| s.tab().rows.iter().map(Row::label).collect());
        assert_eq!(root_labels, vec!["payload"]);
        assert!(browser.read_untracked(|s| {
            s.tab()
                .rows
                .iter()
                .all(|row| row.live_local_path().is_none())
        }));

        // 2. Enter `payload` subdir, verify hidden filtering & sorting.
        let payload_addr = zip_root.child("payload").expect("payload child");
        nav.open(Location::Archive(payload_addr.clone()));
        wait_for_ui(harness, "zip payload dir loaded", |_| {
            browser.read_untracked(|s| {
                matches!(
                    s.tab().navigation.location(),
                    Location::Archive(addr) if addr == &payload_addr
                ) && !s.tab().navigation.is_loading()
            })
        });
        let visible_labels: Vec<String> =
            browser.read_untracked(|s| s.tab().rows.iter().map(Row::label).collect());
        assert_eq!(visible_labels, vec!["docs", "big.bin", "readme.txt"]);

        browser.edit_preferences(|prefs| prefs.files.show_hidden = true);
        wait_for_ui(harness, "hidden entry visible in archive", |_| {
            browser.read_untracked(|s| s.tab().rows.iter().any(|r| r.label() == ".hidden"))
        });

        Rows(browser).apply_tab_sort(|mut sort| {
            sort.key = Key::Size;
            sort.direction = Direction::Descending;
            sort
        });
        let sorted_labels: Vec<String> =
            browser.read_untracked(|s| s.tab().rows.iter().map(Row::label).collect());
        assert_eq!(sorted_labels[0], "docs");
        assert_eq!(sorted_labels[1], "big.bin");

        nav.filter("read".to_owned());
        let filtered_labels: Vec<String> =
            browser.read_untracked(|s| s.tab().rows.iter().map(Row::label).collect());
        assert_eq!(filtered_labels, vec!["readme.txt"]);
        nav.filter(String::new());

        // 3. Parent steps back to archive root, then out to host directory.
        nav.parent();
        wait_for_ui(harness, "parent back to archive root", |_| {
            browser.read_untracked(|s| {
                s.tab().navigation.location() == &Location::Archive(zip_root.clone())
                    && !s.tab().navigation.is_loading()
            })
        });
        nav.parent();
        wait_for_ui(harness, "parent back to host dir", |_| {
            browser.read_untracked(|s| {
                s.tab().navigation.location() == &Location::from(host_for_test.as_path())
                    && !s.tab().navigation.is_loading()
            })
        });

        // 4. Browse `.tar.gz` and single-file `.gz`.
        let tar_root = ArchiveAddress::root(&tar_gz_path);
        nav.open(Location::Archive(tar_root));
        wait_for_ui(harness, "tar.gz root loaded", |_| {
            browser.read_untracked(|s| {
                matches!(s.tab().contents, Contents::Archive { .. })
                    && !s.tab().navigation.is_loading()
                    && s.tab().rows.iter().any(|r| r.label() == "payload")
            })
        });

        let gz_root = ArchiveAddress::root(&gz_path);
        nav.open(Location::Archive(gz_root));
        wait_for_ui(harness, "single .gz loaded", |_| {
            browser.read_untracked(|s| {
                matches!(s.tab().contents, Contents::Archive { .. })
                    && !s.tab().navigation.is_loading()
                    && s.tab().rows.iter().any(|r| r.label() == "single.log")
            })
        });

        // 5. Encrypted 7z opens ArchivePassword prompt, retries on wrong password, unlocks on right one.
        let enc_root = ArchiveAddress::root(&enc_7z_path);
        nav.open(Location::Archive(enc_root.clone()));
        wait_for_ui(harness, "encrypted 7z prompts for password", |_| {
            matches!(
                browser.prompts().active().get_untracked(),
                Prompt::ArchivePassword(_)
            )
        });
        let wrong_gen = browser.prompts().generation().get_untracked();
        let wrong_cb = match browser.prompts().active().get_untracked() {
            Prompt::ArchivePassword(req) => {
                assert_eq!(req.archive_name, "secret.7z");
                assert!(req.initial_error.is_none());
                req.respond
            }
            _ => panic!("expected ArchivePassword prompt"),
        };
        assert!(
            browser
                .prompts()
                .close_if_current(wrong_gen, |p| matches!(p, Prompt::ArchivePassword(_)))
        );
        wrong_cb(Some("wrong".to_owned()));
        wait_for_ui(harness, "wrong password re-prompts with error", |_| {
            matches!(
                browser.prompts().active().get_untracked(),
                Prompt::ArchivePassword(ref req) if req.initial_error.is_some()
            )
        });
        let right_gen = browser.prompts().generation().get_untracked();
        let right_cb = match browser.prompts().active().get_untracked() {
            Prompt::ArchivePassword(req) => req.respond,
            _ => panic!("expected ArchivePassword retry prompt"),
        };
        assert!(
            browser
                .prompts()
                .close_if_current(right_gen, |p| matches!(p, Prompt::ArchivePassword(_)))
        );
        right_cb(Some("s3cr3t!".to_owned()));
        wait_for_ui(harness, "encrypted 7z unlocked and listed", |_| {
            browser.read_untracked(|s| {
                matches!(s.tab().contents, Contents::Archive { .. })
                    && s.tab().navigation.location() == &Location::Archive(enc_root.clone())
                    && !s.tab().navigation.is_loading()
                    && s.tab().rows.iter().any(|r| r.label() == "readme.txt")
            })
        });
    });

    // 6. Picker mode refuses archive navigation and reports a notice.
    let picker_dir = temp.path().join("picker-host");
    fs::create_dir_all(&picker_dir).expect("create picker host dir");
    let picker_zip = picker_dir.join("blocked.zip");
    build_archive(
        std::slice::from_ref(&readme),
        &picker_zip,
        CreateOptions::default(),
    );
    let picker_dir_expected = picker_dir.clone();
    with_browser(
        picker_dir,
        Some(pick_files::Options::default()),
        move |harness, browser| {
            Navigator(browser).open(Location::Archive(ArchiveAddress::root(&picker_zip)));
            harness.settle(4);
            assert_eq!(
                browser.read_untracked(|s| s.tab().navigation.location().clone()),
                Location::from(picker_dir_expected.as_path())
            );
            assert_eq!(
                browser.chrome().notice.get_untracked().as_deref(),
                Some("Archives cannot be opened in the file picker.")
            );
        },
    );
}
