use std::path::PathBuf;

use gds::service::remote::Address;

use super::{
    devices::pending_removals_include,
    lifecycle::preview_slice,
    paste::DropTargetDisposition,
    remote::{classify_uri_payload, renamed_remote_address, server_affected_tab_ids},
};
use crate::entities::location::{
    Location,
    places::Places,
    volumes::{DeviceAction, DeviceKind, Drive, Snapshot, Volume, VolumeId},
};
use crate::pages::workspace::state::model::Tab;

fn sample_volume(attachment: &str, drive: &str) -> Volume {
    Volume {
        id: VolumeId {
            stable: Some(format!("uuid-{attachment}")),
            attachment: attachment.to_owned(),
        },
        object: format!("/org/freedesktop/UDisks2/block_devices/{attachment}"),
        drive: Some(drive.to_owned()),
        backing_encrypted: None,
        crypto_uuid: None,
        name: attachment.to_owned(),
        size: 1024,
        label: attachment.to_owned(),
        filesystem: "ext4".to_owned(),
        read_only: false,
        locked: false,
        mountable: true,
        system_mount: false,
        mount_points: vec![PathBuf::from(format!("/run/media/{attachment}"))],
        visible: true,
        hint_icon_name: None,
        hint_symbolic_icon_name: None,
    }
}

#[test]
fn classify_uri_payload_separates_local_and_remote_uris() {
    let payload = classify_uri_payload(&[
        "file:///tmp/demo.txt".to_owned(),
        "sftp://alice@example.com/srv/notes.md".to_owned(),
        "/tmp/plain".to_owned(),
    ]);
    assert_eq!(
        payload.local,
        vec![PathBuf::from("/tmp/demo.txt"), PathBuf::from("/tmp/plain")]
    );
    assert_eq!(payload.remote.len(), 1);
    assert_eq!(payload.remote[0].host(), "example.com");
}

#[test]
fn renamed_remote_address_validates_and_replaces_leaf_preserving_host() {
    let addr =
        Address::parse("sftp://alice@example.com/srv/old.txt").expect("valid remote test address");
    let renamed = renamed_remote_address(&addr, "new.txt").expect("valid renamed target");
    assert_eq!(renamed.name(), "new.txt");
    assert_eq!(renamed.host(), "example.com");
    assert!(renamed_remote_address(&addr, "bad/name").is_err());
}

#[test]
fn server_affected_tab_ids_matches_all_tabs_sharing_disconnected_server() {
    let places = Places::default();
    let addr_a1 = Address::parse("sftp://alice@alpha.example/srv").expect("valid sftp a1");
    let addr_a2 = Address::parse("sftp://alice@alpha.example/var/log").expect("valid sftp a2");
    let addr_b = Address::parse("sftp://alice@beta.example/srv").expect("valid sftp b");
    let key_alpha = addr_a1.connection_key();

    let tabs = vec![
        Tab::new(10, Location::Remote(addr_a1), &places, false),
        Tab::new(
            20,
            Location::from(PathBuf::from("/tmp").as_path()),
            &places,
            false,
        ),
        Tab::new(30, Location::Remote(addr_b), &places, false),
        Tab::new(40, Location::Remote(addr_a2), &places, true),
    ];

    assert_eq!(server_affected_tab_ids(&tabs, &key_alpha), vec![10, 40]);
}

#[test]
fn pending_removals_marks_all_sibling_drive_volumes_busy_while_draining() {
    let drive_usb = Drive {
        id: "usb-drive-1".to_owned(),
        name: "USB Stick".to_owned(),
        kind: DeviceKind::Usb,
        can_power_off: true,
        can_eject: true,
        sibling_id: Some("usb-enclosure-1".to_owned()),
    };
    let drive_other = Drive {
        id: "nvme-drive-1".to_owned(),
        name: "Internal NVMe".to_owned(),
        kind: DeviceKind::Disk,
        can_power_off: false,
        can_eject: false,
        sibling_id: None,
    };
    let vol_usb_p1 = sample_volume("sdb1", "usb-drive-1");
    let vol_usb_p2 = sample_volume("sdb2", "usb-drive-1");
    let vol_nvme = sample_volume("nvme0n1p2", "nvme-drive-1");

    let snapshot = Snapshot {
        drives: vec![drive_usb, drive_other],
        volumes: vec![vol_usb_p1.clone(), vol_usb_p2.clone(), vol_nvme.clone()],
    };
    let pending = vec![DeviceAction::Unmount(vol_usb_p1.id.clone())];

    assert!(pending_removals_include(
        &snapshot,
        &pending,
        &vol_usb_p1.id
    ));
    assert!(pending_removals_include(
        &snapshot,
        &pending,
        &vol_usb_p2.id
    ));
    assert!(!pending_removals_include(&snapshot, &pending, &vol_nvme.id));
}

#[test]
fn preview_slice_caps_preview_at_five_items_and_reports_overflow() {
    let names = vec![
        "one".to_owned(),
        "two".to_owned(),
        "three".to_owned(),
        "four".to_owned(),
        "five".to_owned(),
        "six".to_owned(),
        "seven".to_owned(),
    ];
    let (items, overflow) = preview_slice(names);
    assert_eq!(items.len(), 5);
    assert_eq!(items[4], "five");
    assert_eq!(overflow, 2);
}

#[test]
fn drop_target_disposition_classifies_same_folder_self_and_descendants() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let other = temp.path().join("other");
    let folder_a = home.join("FolderA");
    let folder_sub = folder_a.join("Sub");
    let note = home.join("note.txt");
    std::fs::create_dir_all(&folder_sub).expect("create FolderA/Sub");
    std::fs::create_dir_all(&other).expect("create other");
    std::fs::write(&note, b"hi").expect("create note.txt");

    // Moving a file or folder into its own parent folder is a silent no-op; explicit Copy proceeds.
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&note), &home, false),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &home, false),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&note), &home, true),
        DropTargetDisposition::Transfer
    );

    // Dropping a folder onto itself (Move or Copy) is a silent no-op.
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &folder_a, false),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &folder_a, true),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &folder_a, false),
        DropTargetDisposition::SilentNoop
    );

    // Dropping a folder into a strict descendant subfolder remains an invalid IntoDescendant drop.
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &folder_sub, false),
        DropTargetDisposition::IntoDescendant
    );
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &folder_sub, true),
        DropTargetDisposition::IntoDescendant
    );

    // Dropping into an unrelated directory proceeds normally.
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &other, false),
        DropTargetDisposition::Transfer
    );

    // Symlink aliases to the same directory or to a descendant are resolved canonically.
    #[cfg(unix)]
    {
        let home_link = temp.path().join("home-link");
        let sub_link = temp.path().join("sub-link");
        std::os::unix::fs::symlink(&home, &home_link).expect("symlink home");
        std::os::unix::fs::symlink(&folder_sub, &sub_link).expect("symlink sub");
        assert_eq!(
            DropTargetDisposition::classify(std::slice::from_ref(&note), &home_link, false),
            DropTargetDisposition::SilentNoop
        );
        assert_eq!(
            DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &sub_link, false),
            DropTargetDisposition::IntoDescendant
        );
    }
}
