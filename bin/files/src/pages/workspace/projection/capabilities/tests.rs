use std::{ffi::OsString, fs, path::PathBuf};

use gds::service::{remote::Address, task_manager::Supervisor};

use super::{
    ContentsCapabilities, FilterAvailability, LocationCapabilities, sortable_columns_for_contents,
};
use crate::entities::{
    file::{
        columns::Column,
        directory::{Entry, EntryDetails, EntryKind},
    },
    location::{Location, VolumeIdentity, scheme::TagAddress},
    tags,
};
use crate::pages::workspace::state::model::Contents;

#[test]
fn location_capabilities_cover_every_location_variant() {
    let remote = Address::parse("sftp://user@example.com/srv").expect("valid remote address");
    let tag = TagAddress::new("work").expect("valid tag address");

    let cases = [
        (
            Location::Directory(OsString::from("/tmp")),
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::Always,
            },
        ),
        (
            Location::Volume {
                identity: VolumeIdentity::Stable("disk-1".to_owned()),
                relative: OsString::new(),
            },
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::Always,
            },
        ),
        (
            Location::Remote(remote),
            LocationCapabilities {
                allowed_in_picker: false,
                supports_grid: true,
                filter: FilterAvailability::Always,
            },
        ),
        (
            Location::Archive(gds::service::archive::ArchiveAddress::root("/tmp/test.zip")),
            LocationCapabilities {
                allowed_in_picker: false,
                supports_grid: true,
                filter: FilterAvailability::Always,
            },
        ),
        (
            Location::Recent,
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::WhenActionsExpanded,
            },
        ),
        (
            Location::Favorites,
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::WhenActionsExpanded,
            },
        ),
        (
            Location::Tags(tag),
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: true,
                filter: FilterAvailability::WhenActionsExpanded,
            },
        ),
        (
            Location::Network,
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: false,
                filter: FilterAvailability::Never,
            },
        ),
        (
            Location::Volumes,
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: false,
                filter: FilterAvailability::Never,
            },
        ),
        (
            Location::Trash,
            LocationCapabilities {
                allowed_in_picker: true,
                supports_grid: false,
                filter: FilterAvailability::Never,
            },
        ),
    ];

    for (location, expected) in cases {
        assert_eq!(
            LocationCapabilities::for_location(&location),
            expected,
            "unexpected capabilities for {location:?}"
        );
    }
}

fn mock_baloo(dir: &std::path::Path) -> tags::Baloo {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    let balooctl = dir.join("balooctl6");
    fs::write(
        &balooctl,
        "#!/bin/sh\necho 'Baloo File Indexer is running'\n",
    )
    .expect("write mock balooctl");
    let kioclient = dir.join("kioclient");
    fs::write(&kioclient, "#!/bin/sh\nexit 0\n").expect("write mock kioclient");
    #[cfg(unix)]
    {
        fs::set_permissions(&balooctl, fs::Permissions::from_mode(0o755))
            .expect("chmod mock balooctl");
        fs::set_permissions(&kioclient, fs::Permissions::from_mode(0o755))
            .expect("chmod mock kioclient");
    }
    let commands = tags::Commands {
        backend: tags::Backend::Baloo,
        control: Some(balooctl),
        kio_client: Some(kioclient),
    };
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let backend = supervisor
        .block_on(tags::Baloo::connect(&commands))
        .expect("block_on connect")
        .expect("connect mock baloo");
    supervisor.shutdown();
    backend
}

#[test]
fn contents_capabilities_and_sortable_columns_cover_every_variant() {
    let basic_sort = vec![Column::Name, Column::Modified, Column::Type, Column::Size];
    let sample_entry = Entry::new(
        PathBuf::from("/tmp/note.txt"),
        OsString::from("note.txt"),
        EntryKind::File,
        Some(12),
        None,
        EntryDetails::default(),
    );

    let dir = Contents::Directory;
    assert_eq!(
        ContentsCapabilities::for_contents(&dir, false, true),
        ContentsCapabilities {
            supports_details: true,
            configurable_columns: true,
            supports_recursive_search: true,
        }
    );
    assert_eq!(
        ContentsCapabilities::for_contents(&dir, false, false),
        ContentsCapabilities {
            supports_details: true,
            configurable_columns: true,
            supports_recursive_search: false,
        }
    );
    assert_eq!(sortable_columns_for_contents(&dir), Column::ALL.to_vec());

    let places = Contents::Places(Vec::new());
    let recent = Contents::Recent(Vec::new());
    for contents in [&places, &recent] {
        assert_eq!(
            ContentsCapabilities::for_contents(contents, false, true),
            ContentsCapabilities {
                supports_details: true,
                configurable_columns: false,
                supports_recursive_search: false,
            }
        );
        assert!(sortable_columns_for_contents(contents).is_empty());
    }

    let tmp = tempfile::tempdir().expect("isolated tempdir");
    let baloo = mock_baloo(tmp.path());
    let empty_tags = Contents::Tags {
        listing: tags::Listing::default(),
        backend: baloo.clone(),
        entries: Vec::new(),
    };
    assert_eq!(
        ContentsCapabilities::for_contents(&empty_tags, true, true),
        ContentsCapabilities {
            supports_details: false,
            configurable_columns: false,
            supports_recursive_search: false,
        }
    );
    assert!(sortable_columns_for_contents(&empty_tags).is_empty());

    let populated_tags = Contents::Tags {
        listing: tags::Listing::default(),
        backend: baloo,
        entries: vec![sample_entry],
    };
    assert_eq!(
        ContentsCapabilities::for_contents(&populated_tags, false, true),
        ContentsCapabilities {
            supports_details: true,
            configurable_columns: true,
            supports_recursive_search: false,
        }
    );
    assert_eq!(sortable_columns_for_contents(&populated_tags), basic_sort);

    let archive_src = tmp.path().join("item.txt");
    fs::write(&archive_src, b"hello").expect("write archive source");
    let archive_path = tmp.path().join("sample.zip");
    let cancel = tokio_util::sync::CancellationToken::new();
    gds::service::archive::create_archive(
        &[archive_src],
        &archive_path,
        &gds::service::archive::CreateOptions::default(),
        &cancel,
        None,
    )
    .expect("create zip fixture");
    let archive_index = gds::service::archive::ArchiveCache::default()
        .open_index(&archive_path, None, &cancel)
        .expect("open archive index");
    let populated_archive = Contents::Archive {
        address: gds::service::archive::ArchiveAddress::root(&archive_path),
        index: archive_index,
        entries: Vec::new(),
    };
    assert_eq!(
        ContentsCapabilities::for_contents(&populated_archive, false, true),
        ContentsCapabilities {
            supports_details: true,
            configurable_columns: false,
            supports_recursive_search: false,
        }
    );
    assert_eq!(
        sortable_columns_for_contents(&populated_archive),
        basic_sort
    );

    let non_detail_variants = [
        Contents::Unavailable("offline".to_owned()),
        Contents::EmptyRemote,
        Contents::EmptyArchive,
        Contents::Network {
            mounts: Vec::new(),
            error: None,
        },
        Contents::Trash(Vec::new()),
        Contents::Volumes,
    ];
    for contents in &non_detail_variants {
        assert_eq!(
            ContentsCapabilities::for_contents(contents, false, true),
            ContentsCapabilities {
                supports_details: false,
                configurable_columns: false,
                supports_recursive_search: false,
            }
        );
        assert!(sortable_columns_for_contents(contents).is_empty());
    }
}
