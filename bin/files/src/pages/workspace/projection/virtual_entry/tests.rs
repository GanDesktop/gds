use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use gds::app::Gds;
use gds::i18n::Language;
use gds::service::remote::{Address, Entry as RemoteEntry, EntryKind as RemoteKind};
use gds::service::task_manager::Supervisor;
use gds::ui::{IconCandidates, IconName};
use zgui::app::Fonts;
use zgui::platform::{AppHandler, PlatformError, Surface};
use zgui::runtime::AppError;
use zgui::view;
use zgui_platform_headless::Harness;

use super::{
    AsVirtualEntry, VirtualEntryKind, VirtualEntryView, matches_virtual_filter,
    sort_virtual_entries, virtual_entry_artwork, virtual_entry_icon_candidates,
    virtual_entry_type_label,
};
use crate::entities::file::{
    directory::{MimeCatalog, MimeGeneration},
    sorting::{Direction, Key, Sort},
};
use crate::shared::i18n as files_i18n;

fn remote_item(name: &str, kind: RemoteKind, size: Option<u64>, secs: u64) -> RemoteEntry {
    let base = Address::parse("sftp://user@example.com/root").expect("valid remote test address");
    let address = base.child(name).expect("valid remote child");
    RemoteEntry {
        address,
        name: name.to_owned(),
        kind,
        size,
        modified: Some(UNIX_EPOCH + Duration::from_secs(secs)),
    }
}

#[derive(Clone)]
struct SyntheticEntry {
    name: &'static str,
    kind: VirtualEntryKind,
    size: Option<u64>,
    modified_secs: Option<u64>,
}

impl SyntheticEntry {
    fn view(&self) -> VirtualEntryView<'_> {
        VirtualEntryView {
            name: self.name,
            kind: self.kind,
            size: self.size,
            modified: self
                .modified_secs
                .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
        }
    }
}

#[test]
fn virtual_entry_kind_maps_all_remote_kinds_and_view_borrows_fields() {
    assert_eq!(
        VirtualEntryKind::from(RemoteKind::Directory),
        VirtualEntryKind::Directory
    );
    assert_eq!(
        VirtualEntryKind::from(RemoteKind::File),
        VirtualEntryKind::File
    );
    assert_eq!(
        VirtualEntryKind::from(RemoteKind::SymbolicLink),
        VirtualEntryKind::SymbolicLink
    );
    assert_eq!(
        VirtualEntryKind::from(RemoteKind::Other),
        VirtualEntryKind::Other
    );

    let entry = remote_item("archive.tar.gz", RemoteKind::File, Some(2048), 42);
    let view = entry.as_virtual_entry();
    assert_eq!(view.name, "archive.tar.gz");
    assert_eq!(view.kind, VirtualEntryKind::File);
    assert_eq!(view.size, Some(2048));
    assert_eq!(view.modified, Some(UNIX_EPOCH + Duration::from_secs(42)));

    assert_eq!(
        VirtualEntryKind::from(gds::service::archive::EntryKind::Directory),
        VirtualEntryKind::Directory
    );
    assert_eq!(
        VirtualEntryKind::from(gds::service::archive::EntryKind::File),
        VirtualEntryKind::File
    );
    assert_eq!(
        VirtualEntryKind::from(gds::service::archive::EntryKind::SymbolicLink),
        VirtualEntryKind::SymbolicLink
    );
    assert_eq!(
        VirtualEntryKind::from(gds::service::archive::EntryKind::Other),
        VirtualEntryKind::Other
    );

    let archive_row = crate::pages::workspace::state::model::ArchiveRow {
        address: gds::service::archive::ArchiveAddress::new(
            "/tmp/test.zip",
            gds::service::archive::ArchivePath::parse("dir/report.txt").expect("inner path"),
        ),
        meta: gds::service::archive::EntryMeta {
            name: "report.txt".to_owned(),
            inner_path: gds::service::archive::ArchivePath::parse("dir/report.txt")
                .expect("inner path"),
            kind: gds::service::archive::EntryKind::File,
            size: Some(1024),
            compressed_size: Some(256),
            modified: Some(UNIX_EPOCH + Duration::from_secs(99)),
            encrypted: true,
            symlink_target: None,
            compression_method: Some("Deflated".to_owned()),
        },
    };
    let archive_view = archive_row.as_virtual_entry();
    assert_eq!(archive_view.name, "report.txt");
    assert_eq!(archive_view.kind, VirtualEntryKind::File);
    assert_eq!(archive_view.size, Some(1024));
    assert_eq!(
        archive_view.modified,
        Some(UNIX_EPOCH + Duration::from_secs(99))
    );
}

#[test]
fn matches_virtual_filter_handles_hidden_empty_and_case_insensitive_queries() {
    let hidden = SyntheticEntry {
        name: ".gitignore",
        kind: VirtualEntryKind::File,
        size: Some(12),
        modified_secs: Some(1),
    };
    let report = SyntheticEntry {
        name: "QuarterlyReport.PDF",
        kind: VirtualEntryKind::File,
        size: Some(4096),
        modified_secs: Some(2),
    };
    let dir = SyntheticEntry {
        name: "Docs",
        kind: VirtualEntryKind::Directory,
        size: None,
        modified_secs: Some(3),
    };

    assert!(!matches_virtual_filter(hidden.view(), "", false));
    assert!(matches_virtual_filter(hidden.view(), "", true));
    assert!(!matches_virtual_filter(hidden.view(), "git", false));
    assert!(matches_virtual_filter(hidden.view(), "git", true));
    assert!(matches_virtual_filter(report.view(), "", false));
    assert!(matches_virtual_filter(report.view(), "report", false));
    assert!(!matches_virtual_filter(dir.view(), "report", true));
}

#[test]
fn sort_virtual_entries_orders_dirs_first_across_name_size_modified_and_type() {
    let fixture = MimeGeneration::fixture();
    let mut entries = vec![
        SyntheticEntry {
            name: "zeta.txt",
            kind: VirtualEntryKind::File,
            size: Some(50),
            modified_secs: Some(10),
        },
        SyntheticEntry {
            name: "dir-b",
            kind: VirtualEntryKind::Directory,
            size: None,
            modified_secs: Some(30),
        },
        SyntheticEntry {
            name: "alpha.txt",
            kind: VirtualEntryKind::File,
            size: Some(50),
            modified_secs: Some(20),
        },
        SyntheticEntry {
            name: "photo.png",
            kind: VirtualEntryKind::File,
            size: Some(5),
            modified_secs: Some(5),
        },
        SyntheticEntry {
            name: "link",
            kind: VirtualEntryKind::SymbolicLink,
            size: None,
            modified_secs: Some(1),
        },
        SyntheticEntry {
            name: "special",
            kind: VirtualEntryKind::Other,
            size: None,
            modified_secs: Some(1),
        },
        SyntheticEntry {
            name: "dir-a",
            kind: VirtualEntryKind::Directory,
            size: None,
            modified_secs: Some(5),
        },
    ];

    sort_virtual_entries(
        &fixture,
        &mut entries,
        Sort {
            key: Key::Name,
            direction: Direction::Ascending,
        },
        SyntheticEntry::view,
    );
    let names: Vec<&str> = entries.iter().map(|e| e.name).collect();
    assert_eq!(
        names,
        vec![
            "dir-a",
            "dir-b",
            "alpha.txt",
            "link",
            "photo.png",
            "special",
            "zeta.txt"
        ]
    );

    sort_virtual_entries(
        &fixture,
        &mut entries,
        Sort {
            key: Key::Name,
            direction: Direction::Descending,
        },
        SyntheticEntry::view,
    );
    let desc_names: Vec<&str> = entries.iter().map(|e| e.name).collect();
    assert_eq!(
        desc_names,
        vec![
            "dir-b",
            "dir-a",
            "zeta.txt",
            "special",
            "photo.png",
            "link",
            "alpha.txt",
        ]
    );

    sort_virtual_entries(
        &fixture,
        &mut entries,
        Sort {
            key: Key::Size,
            direction: Direction::Ascending,
        },
        SyntheticEntry::view,
    );
    let size_asc: Vec<&str> = entries.iter().map(|e| e.name).collect();
    assert_eq!(
        size_asc,
        vec![
            "dir-a",
            "dir-b",
            "photo.png",
            "alpha.txt",
            "zeta.txt",
            "link",
            "special",
        ]
    );

    sort_virtual_entries(
        &fixture,
        &mut entries,
        Sort {
            key: Key::Size,
            direction: Direction::Descending,
        },
        SyntheticEntry::view,
    );
    let size_desc: Vec<&str> = entries.iter().map(|e| e.name).collect();
    assert_eq!(
        size_desc,
        vec![
            "dir-a",
            "dir-b",
            "alpha.txt",
            "zeta.txt",
            "photo.png",
            "link",
            "special",
        ]
    );

    sort_virtual_entries(
        &fixture,
        &mut entries,
        Sort {
            key: Key::Modified,
            direction: Direction::Ascending,
        },
        SyntheticEntry::view,
    );
    assert_eq!(entries[0].name, "dir-a");
    assert_eq!(entries[1].name, "dir-b");
    assert_eq!(entries[2].name, "link");
    assert_eq!(entries[3].name, "special");
    assert_eq!(entries[4].name, "photo.png");

    sort_virtual_entries(
        &fixture,
        &mut entries,
        Sort {
            key: Key::Type,
            direction: Direction::Ascending,
        },
        SyntheticEntry::view,
    );
    assert_eq!(entries[0].name, "dir-a");
    assert_eq!(entries[1].name, "dir-b");
    assert_eq!(entries[2].name, "alpha.txt");
    assert_eq!(entries[3].name, "zeta.txt");
    assert_eq!(entries[4].name, "photo.png");
    assert_eq!(entries[5].name, "link");
    assert_eq!(entries[6].name, "special");
}

#[test]
fn virtual_entry_artwork_icon_candidates_and_type_labels_match_kind_contract() {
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

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let scope = supervisor.scope();
    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(320.0, 240.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let app = MimeCatalog::install_fixture(Gds::install(scope.clone()));
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));

            let dir = VirtualEntryView {
                name: "docs",
                kind: VirtualEntryKind::Directory,
                size: None,
                modified: None,
            };
            assert_eq!(virtual_entry_artwork(dir), (IconName::Folder, None, true));
            assert_eq!(
                virtual_entry_icon_candidates(dir),
                IconCandidates::from("folder")
            );
            assert_eq!(virtual_entry_type_label(dir), "Folder");

            let other = VirtualEntryView {
                name: "fifo",
                kind: VirtualEntryKind::Other,
                size: None,
                modified: None,
            };
            assert_eq!(
                virtual_entry_artwork(other),
                (IconName::FileQuestionMark, None, false)
            );
            assert!(virtual_entry_icon_candidates(other).is_empty());
            assert_eq!(virtual_entry_type_label(other), "Other");

            let image_file = VirtualEntryView {
                name: "photo.png",
                kind: VirtualEntryKind::File,
                size: Some(128),
                modified: None,
            };
            assert_eq!(
                virtual_entry_artwork(image_file),
                (IconName::FileImage, None, false)
            );
            assert!(!virtual_entry_icon_candidates(image_file).is_empty());
            assert!(!virtual_entry_type_label(image_file).is_empty());

            let unknown_file = VirtualEntryView {
                name: "blob.unknownext",
                kind: VirtualEntryKind::File,
                size: Some(4),
                modified: None,
            };
            assert_eq!(
                virtual_entry_artwork(unknown_file),
                (IconName::File, None, false)
            );
            assert!(!virtual_entry_icon_candidates(unknown_file).is_empty());
            assert_eq!(virtual_entry_type_label(unknown_file), "File");

            let image_link = VirtualEntryView {
                name: "cover.png",
                kind: VirtualEntryKind::SymbolicLink,
                size: None,
                modified: None,
            };
            assert_eq!(
                virtual_entry_artwork(image_link),
                (IconName::FileImage, Some(IconName::Link), false)
            );
            assert!(!virtual_entry_icon_candidates(image_link).is_empty());
            assert_eq!(virtual_entry_type_label(image_link), "Symbolic link");

            let unknown_link = VirtualEntryView {
                name: "shortcut",
                kind: VirtualEntryKind::SymbolicLink,
                size: None,
                modified: None,
            };
            assert_eq!(
                virtual_entry_artwork(unknown_link),
                (IconName::Link, None, false)
            );
            assert!(virtual_entry_icon_candidates(unknown_link).is_empty());
            assert_eq!(virtual_entry_type_label(unknown_link), "Symbolic link");

            view! { box {} }
        })
        .expect("run headless virtual entry presentation test");
    supervisor.shutdown();
}
