use std::{
    fs,
    path::{Path, PathBuf},
};

use super::network::{
    FreebsdMountKind, classify_freebsd_mount, discover_network_mounts, is_gvfs_network_entry,
    mounts_from,
};
use gds::service::desktop::mountinfo::unescape_octal as unescape;

#[test]
fn unescape_decodes_mountinfo_octal_sequences() {
    let raw = br"/mnt/Share\040With\011Tab\012Line\134Slash";
    assert_eq!(
        unescape(raw),
        b"/mnt/Share With\tTab\nLine\\Slash".as_slice()
    );
}

#[test]
fn mounts_from_filters_network_kinds_and_unescapes_paths() {
    let sample = br#"29 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
44 29 0:39 / /mnt/nas\040media rw,relatime - nfs4 10.0.0.2:/media rw
45 29 0:40 / /mnt/windows rw,relatime - cifs //server/share rw
46 29 0:41 / relative/path rw,relatime - smb3 //server/rel rw
47 29 0:42 / /run/user/1000/gvfs rw,nosuid,nodev - fuse.gvfsd-fuse gvfsd-fuse rw
"#;
    let parsed = mounts_from(sample);
    assert_eq!(
        parsed,
        vec![
            (PathBuf::from("/mnt/nas media"), b"nfs4".to_vec()),
            (PathBuf::from("/mnt/windows"), b"cifs".to_vec()),
            (
                PathBuf::from("/run/user/1000/gvfs"),
                b"fuse.gvfsd-fuse".to_vec()
            ),
        ]
    );
}

#[test]
fn gvfs_entry_filter_recognizes_supported_network_schemes() {
    assert!(is_gvfs_network_entry(
        b"smb-share:server=nas.local,share=docs"
    ));
    assert!(is_gvfs_network_entry(b"sftp:host=example.com,user=alice"));
    assert!(!is_gvfs_network_entry(b"mtp:host=phone"));
    assert!(!is_gvfs_network_entry(b"gphoto2:host=camera"));
}

#[test]
fn discover_network_mounts_expands_gvfs_and_deduplicates() {
    let temp = tempfile::tempdir().expect("create temporary gvfs directory");
    let sftp_dir = temp.path().join("sftp:host=box.local");
    let smb_dir = temp.path().join("smb-share:server=box.local,share=pub");
    let ignored_dir = temp.path().join("mtp:host=android");
    fs::create_dir(&sftp_dir).expect("create sftp mount entry");
    fs::create_dir(&smb_dir).expect("create smb mount entry");
    fs::create_dir(&ignored_dir).expect("create non-network gvfs entry");

    let gvfs_path = temp.path().to_string_lossy().replace(' ', r"\040");
    let mountinfo = format!(
        "51 29 0:44 / /mnt/nfs rw - nfs4 10.0.0.1:/export rw\n\
         52 29 0:44 / /mnt/nfs rw - nfs4 10.0.0.1:/export rw\n\
         53 29 0:45 / {gvfs_path} rw - fuse.gvfsd-fuse gvfsd-fuse rw\n"
    );

    let discovered =
        discover_network_mounts(mountinfo.as_bytes()).expect("discover network mounts");
    let mut expected = vec![PathBuf::from("/mnt/nfs"), sftp_dir, smb_dir];
    expected.sort();
    assert_eq!(discovered, expected);
}

#[test]
fn freebsd_mount_classifier_handles_network_types_and_mfsnamelen_gvfs() {
    assert_eq!(
        classify_freebsd_mount(b"nfs", Path::new("/mnt/nas")),
        Some(FreebsdMountKind::Direct)
    );
    assert_eq!(
        classify_freebsd_mount(b"smbfs", Path::new("/mnt/smb")),
        Some(FreebsdMountKind::Direct)
    );
    assert_eq!(
        classify_freebsd_mount(b"fusefs.sshfs", Path::new("/mnt/ssh")),
        Some(FreebsdMountKind::Direct)
    );
    assert_eq!(
        classify_freebsd_mount(b"fusefs.gvfsd-fu", Path::new("/var/run/user/1001/gvfs")),
        Some(FreebsdMountKind::Gvfs)
    );
    assert_eq!(
        classify_freebsd_mount(b"fusefs", Path::new("/var/run/user/1001/gvfs")),
        Some(FreebsdMountKind::Gvfs)
    );
    assert_eq!(
        classify_freebsd_mount(b"fusefs", Path::new("/mnt/local-fuse")),
        None
    );
    assert_eq!(classify_freebsd_mount(b"ufs", Path::new("/")), None);
    assert_eq!(classify_freebsd_mount(b"nfs", Path::new("relative")), None);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[tokio::test]
async fn udisks_parse_handles_bsdisks_drive_and_volume_properties() {
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Str, Value};

    use super::{
        DeviceKind,
        udisks::{Interfaces, Objects, Properties, parse},
    };

    fn path(raw: &str) -> OwnedObjectPath {
        ObjectPath::try_from(raw).expect("valid object path").into()
    }

    fn path_val(raw: &str) -> OwnedValue {
        Value::from(ObjectPath::try_from(raw).expect("valid object path"))
            .try_to_owned()
            .expect("owned object path value")
    }

    fn str_val(raw: &str) -> OwnedValue {
        OwnedValue::from(Str::from(raw))
    }

    let mut objects = Objects::new();

    // Internal disk reported by FreeBSD `bsdisks`: `Removable: true` alongside
    // `bsdisks_IsHotpluggable: false` and `bsdisks_ConnectionBus: "scsi"`.
    let mut sys_drive = Properties::new();
    sys_drive.insert("Vendor".into(), str_val("VirtIO"));
    sys_drive.insert("Model".into(), str_val("Block Device"));
    sys_drive.insert("ConnectionBus".into(), str_val(""));
    sys_drive.insert("bsdisks_ConnectionBus".into(), str_val("scsi"));
    sys_drive.insert("Removable".into(), OwnedValue::from(true));
    sys_drive.insert("MediaRemovable".into(), OwnedValue::from(true));
    sys_drive.insert("bsdisks_IsHotpluggable".into(), OwnedValue::from(false));
    objects.insert(
        path("/org/freedesktop/UDisks2/drives/vtbd0"),
        Interfaces::from([("org.freedesktop.UDisks2.Drive".into(), sys_drive)]),
    );

    // USB flash drive reported by FreeBSD `bsdisks`: `bsdisks_ConnectionBus: "usb"`.
    let mut usb_drive = Properties::new();
    usb_drive.insert("Vendor".into(), str_val("SanDisk"));
    usb_drive.insert("Model".into(), str_val("Ultra"));
    usb_drive.insert("ConnectionBus".into(), str_val(""));
    usb_drive.insert("bsdisks_ConnectionBus".into(), str_val("usb"));
    usb_drive.insert("bsdisks_IsHotpluggable".into(), OwnedValue::from(true));
    usb_drive.insert("CanPowerOff".into(), OwnedValue::from(true));
    objects.insert(
        path("/org/freedesktop/UDisks2/drives/da0"),
        Interfaces::from([("org.freedesktop.UDisks2.Drive".into(), usb_drive)]),
    );

    // Root UFS partition mounted at `/`.
    let mut root_block = Properties::new();
    root_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/vtbd0"),
    );
    root_block.insert("IdLabel".into(), str_val("rootfs"));
    root_block.insert("IdType".into(), str_val("ufs"));
    root_block.insert("Size".into(), OwnedValue::from(82_000_000_000u64));
    root_block.insert("HintSystem".into(), OwnedValue::from(true));
    root_block.insert("HintIgnore".into(), OwnedValue::from(false));
    let mut root_fs = Properties::new();
    root_fs.insert(
        "MountPoints".into(),
        Value::from(vec![b"/\0".to_vec()])
            .try_to_owned()
            .expect("mount points value"),
    );
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/vtbd0p5"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), root_block),
            ("org.freedesktop.UDisks2.Filesystem".into(), root_fs),
        ]),
    );

    // Unmounted internal system partition (`HintSystem: true`, `bsdisks_IsHotpluggable: false`)
    // must NOT be treated as removable just because `bsdisks` sets `Removable: true`.
    let mut unmounted_sys_block = Properties::new();
    unmounted_sys_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/vtbd0"),
    );
    unmounted_sys_block.insert("IdLabel".into(), str_val("recovery"));
    unmounted_sys_block.insert("IdType".into(), str_val("ufs"));
    unmounted_sys_block.insert("HintSystem".into(), OwnedValue::from(true));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/vtbd0p4"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), unmounted_sys_block),
            (
                "org.freedesktop.UDisks2.Filesystem".into(),
                Properties::new(),
            ),
        ]),
    );

    // Unmounted USB partition (`bsdisks_ConnectionBus: "usb"`, `HintSystem: true` or false)
    // remains visible as a hotpluggable USB volume.
    let mut usb_block = Properties::new();
    usb_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/da0"),
    );
    usb_block.insert("IdLabel".into(), str_val("DATA"));
    usb_block.insert("IdType".into(), str_val("msdosfs"));
    usb_block.insert("HintSystem".into(), OwnedValue::from(true));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/da0p1"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), usb_block),
            (
                "org.freedesktop.UDisks2.Filesystem".into(),
                Properties::new(),
            ),
        ]),
    );

    let snapshot = parse(&objects).await;
    assert_eq!(
        snapshot
            .drive("/org/freedesktop/UDisks2/drives/vtbd0")
            .map(|d| d.kind),
        Some(DeviceKind::Disk)
    );
    assert_eq!(
        snapshot
            .drive("/org/freedesktop/UDisks2/drives/da0")
            .map(|d| d.kind),
        Some(DeviceKind::Usb)
    );

    let root = snapshot
        .volumes
        .iter()
        .find(|v| v.object.ends_with("/vtbd0p5"))
        .expect("root volume");
    assert!(root.visible);
    assert!(root.system_mount);
    assert!(!root.can_unmount());

    let recovery = snapshot
        .volumes
        .iter()
        .find(|v| v.object.ends_with("/vtbd0p4"))
        .expect("recovery volume");
    assert!(
        !recovery.visible,
        "unmounted internal bsdisks system partition must stay hidden"
    );

    let usb = snapshot
        .volumes
        .iter()
        .find(|v| v.object.ends_with("/da0p1"))
        .expect("usb volume");
    assert!(usb.visible);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[tokio::test]
async fn udisks_parse_handles_locked_and_unlocked_luks_volumes_and_icon_hints() {
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Str, Value};

    use super::{
        DeviceAction, DeviceKind,
        udisks::{Interfaces, Objects, Properties, is_incorrect_passphrase_dbus_error, parse},
    };

    fn path(raw: &str) -> OwnedObjectPath {
        ObjectPath::try_from(raw).expect("valid object path").into()
    }

    fn path_val(raw: &str) -> OwnedValue {
        Value::from(ObjectPath::try_from(raw).expect("valid object path"))
            .try_to_owned()
            .expect("owned object path value")
    }

    fn str_val(raw: &str) -> OwnedValue {
        OwnedValue::from(Str::from(raw))
    }

    let mut objects = Objects::new();

    let mut usb_drive = Properties::new();
    usb_drive.insert("Vendor".into(), str_val("SanDisk"));
    usb_drive.insert("Model".into(), str_val("Vault"));
    usb_drive.insert("ConnectionBus".into(), str_val("usb"));
    usb_drive.insert("Removable".into(), OwnedValue::from(true));
    usb_drive.insert("CanPowerOff".into(), OwnedValue::from(true));
    objects.insert(
        path("/org/freedesktop/UDisks2/drives/usb0"),
        Interfaces::from([("org.freedesktop.UDisks2.Drive".into(), usb_drive)]),
    );

    // Locked LUKS partition with custom icon hint.
    let mut luks_block = Properties::new();
    luks_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/usb0"),
    );
    luks_block.insert("IdUUID".into(), str_val("luks-uuid-1234"));
    luks_block.insert("IdType".into(), str_val("crypto_LUKS"));
    luks_block.insert("HintName".into(), str_val("Secret USB"));
    luks_block.insert("HintIconName".into(), str_val("drive-removable-media-usb"));
    luks_block.insert(
        "HintSymbolicIconName".into(),
        str_val("drive-removable-media-usb-symbolic"),
    );
    luks_block.insert("Size".into(), OwnedValue::from(64_000_000_000u64));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/sdb1"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), luks_block),
            (
                "org.freedesktop.UDisks2.Encrypted".into(),
                Properties::new(),
            ),
        ]),
    );

    let locked_snapshot = parse(&objects).await;
    assert_eq!(locked_snapshot.volumes.len(), 1);
    let locked_vol = &locked_snapshot.volumes[0];
    assert!(locked_vol.locked);
    assert!(locked_vol.can_unlock());
    assert!(!locked_vol.can_lock());
    assert_eq!(locked_vol.crypto_uuid.as_deref(), Some("luks-uuid-1234"));
    assert_eq!(locked_vol.backing_encrypted, None);
    assert_eq!(
        locked_vol.hint_icon_name.as_deref(),
        Some("drive-removable-media-usb")
    );
    assert_eq!(
        locked_vol.preferred_icon_hint(),
        Some("drive-removable-media-usb-symbolic")
    );
    assert!(locked_vol.visible);

    // Now unlock: cleartext `dm-0` has `Drive: "/"` and `CryptoBackingDevice: sdb1`.
    let mut dm_block = Properties::new();
    dm_block.insert("Drive".into(), path_val("/"));
    dm_block.insert(
        "CryptoBackingDevice".into(),
        path_val("/org/freedesktop/UDisks2/block_devices/sdb1"),
    );
    dm_block.insert("IdUUID".into(), str_val("fs-uuid-5678"));
    dm_block.insert("IdLabel".into(), str_val("VAULT"));
    dm_block.insert("IdType".into(), str_val("ext4"));
    dm_block.insert("HintSystem".into(), OwnedValue::from(true));
    dm_block.insert("Size".into(), OwnedValue::from(63_900_000_000u64));
    let mut dm_fs = Properties::new();
    dm_fs.insert(
        "MountPoints".into(),
        Value::from(vec![b"/run/media/user/VAULT\0".to_vec()])
            .try_to_owned()
            .expect("mount points value"),
    );
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/dm_2d0"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), dm_block),
            ("org.freedesktop.UDisks2.Filesystem".into(), dm_fs),
        ]),
    );

    let unlocked_snapshot = parse(&objects).await;
    assert_eq!(unlocked_snapshot.volumes.len(), 1);
    let unlocked_vol = &unlocked_snapshot.volumes[0];
    assert!(!unlocked_vol.locked);
    assert!(!unlocked_vol.can_unlock());
    assert!(unlocked_vol.can_lock());
    assert_eq!(
        unlocked_vol.backing_encrypted.as_deref(),
        Some("/org/freedesktop/UDisks2/block_devices/sdb1")
    );
    assert_eq!(unlocked_vol.crypto_uuid.as_deref(), Some("luks-uuid-1234"));
    assert_eq!(
        unlocked_vol.drive.as_deref(),
        Some("/org/freedesktop/UDisks2/drives/usb0")
    );
    assert_eq!(
        unlocked_snapshot
            .drive(unlocked_vol.drive.as_deref().expect("inherited drive"))
            .map(|d| d.kind),
        Some(DeviceKind::Usb)
    );
    assert!(unlocked_snapshot.supports_removal(&DeviceAction::Lock(unlocked_vol.id.clone())));
    assert!(unlocked_snapshot.supports_removal(&DeviceAction::PowerOff(unlocked_vol.id.clone())));
    assert_eq!(
        unlocked_vol.preferred_icon_hint(),
        Some("drive-removable-media-usb-symbolic")
    );

    // Ensure `DeviceAction::Unlock` Debug redacts passphrases.
    let debug = format!(
        "{:?}",
        DeviceAction::Unlock {
            volume: locked_vol.id.clone(),
            passphrase: "super-secret-passphrase".into(),
            mount_after: true,
        }
    );
    assert!(!debug.contains("super-secret-passphrase"));
    assert!(debug.contains("<redacted>"));

    // Verify D-Bus error classification distinguishes wrong passphrase from polkit denials.
    assert!(is_incorrect_passphrase_dbus_error(
        "org.freedesktop.UDisks2.Error.Failed",
        "Error unlocking /dev/sdb1: Failed to activate device: Operation not permitted"
    ));
    assert!(is_incorrect_passphrase_dbus_error(
        "org.freedesktop.UDisks2.Error.Failed",
        "No key available with this passphrase."
    ));
    assert!(!is_incorrect_passphrase_dbus_error(
        "org.freedesktop.UDisks2.Error.NotAuthorizedDismissed",
        "Authentication dismissed"
    ));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[tokio::test]
async fn udisks_parse_filters_system_loops_virtual_images_and_auxiliary_system_mounts() {
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Str, Value};

    use super::udisks::{Interfaces, Objects, Properties, parse};

    fn path(raw: &str) -> OwnedObjectPath {
        ObjectPath::try_from(raw).expect("valid object path").into()
    }

    fn path_val(raw: &str) -> OwnedValue {
        Value::from(ObjectPath::try_from(raw).expect("valid object path"))
            .try_to_owned()
            .expect("owned object path value")
    }

    fn str_val(raw: &str) -> OwnedValue {
        OwnedValue::from(Str::from(raw))
    }

    fn mount_val(paths: &[&[u8]]) -> OwnedValue {
        let entries: Vec<Vec<u8>> = paths
            .iter()
            .map(|raw| {
                let mut bytes = raw.to_vec();
                bytes.push(0);
                bytes
            })
            .collect();
        Value::from(entries)
            .try_to_owned()
            .expect("mount points value")
    }

    let mut objects = Objects::new();

    let mut internal_drive = Properties::new();
    internal_drive.insert("Vendor".into(), str_val("Samsung"));
    internal_drive.insert("Model".into(), str_val("990 PRO"));
    internal_drive.insert("ConnectionBus".into(), str_val(""));
    internal_drive.insert("Removable".into(), OwnedValue::from(false));
    objects.insert(
        path("/org/freedesktop/UDisks2/drives/nvme0"),
        Interfaces::from([("org.freedesktop.UDisks2.Drive".into(), internal_drive)]),
    );

    // 1. Ubuntu Snap squashfs loop device (`SetupByUID = 0`, `HintIgnore = false`, `HintSystem = true`).
    let mut snap_block = Properties::new();
    snap_block.insert("Drive".into(), path_val("/"));
    snap_block.insert("IdType".into(), str_val("squashfs"));
    snap_block.insert("ReadOnly".into(), OwnedValue::from(true));
    snap_block.insert("HintIgnore".into(), OwnedValue::from(false));
    snap_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut snap_loop = Properties::new();
    snap_loop.insert("SetupByUID".into(), OwnedValue::from(0u32));
    let mut snap_fs = Properties::new();
    snap_fs.insert("MountPoints".into(), mount_val(&[b"/snap/firefox/4848"]));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/loop0"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), snap_block),
            ("org.freedesktop.UDisks2.Loop".into(), snap_loop),
            ("org.freedesktop.UDisks2.Filesystem".into(), snap_fs),
        ]),
    );

    // 2. Non-loop virtual read-only image (`Drive = "/"`, `erofs`, no Loop interface).
    let mut erofs_block = Properties::new();
    erofs_block.insert("Drive".into(), path_val("/"));
    erofs_block.insert("IdType".into(), str_val("erofs"));
    erofs_block.insert("ReadOnly".into(), OwnedValue::from(true));
    erofs_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut erofs_fs = Properties::new();
    erofs_fs.insert("MountPoints".into(), mount_val(&[b"/run/ostree/ro"]));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/dm_2d9"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), erofs_block),
            ("org.freedesktop.UDisks2.Filesystem".into(), erofs_fs),
        ]),
    );

    // 3. User-attached ISO loop image (`SetupByUID = 1000`).
    let mut user_iso_block = Properties::new();
    user_iso_block.insert("Drive".into(), path_val("/"));
    user_iso_block.insert("IdLabel".into(), str_val("UBUNTU_ISO"));
    user_iso_block.insert("IdType".into(), str_val("iso9660"));
    user_iso_block.insert("ReadOnly".into(), OwnedValue::from(true));
    user_iso_block.insert("HintSystem".into(), OwnedValue::from(false));
    let mut user_iso_loop = Properties::new();
    user_iso_loop.insert("SetupByUID".into(), OwnedValue::from(1000u32));
    let mut user_iso_fs = Properties::new();
    user_iso_fs.insert(
        "MountPoints".into(),
        mount_val(&[b"/run/media/alice/UBUNTU_ISO"]),
    );
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/loop1"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), user_iso_block),
            ("org.freedesktop.UDisks2.Loop".into(), user_iso_loop),
            ("org.freedesktop.UDisks2.Filesystem".into(), user_iso_fs),
        ]),
    );

    // 4. User-attached partitioned disk image: partition `loop2p1` inherits `Loop` from `loop2`.
    let mut user_img_table_block = Properties::new();
    user_img_table_block.insert("Drive".into(), path_val("/"));
    user_img_table_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut user_img_loop = Properties::new();
    user_img_loop.insert("SetupByUID".into(), OwnedValue::from(1000u32));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/loop2"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), user_img_table_block),
            ("org.freedesktop.UDisks2.Loop".into(), user_img_loop),
        ]),
    );
    let mut user_img_part_block = Properties::new();
    user_img_part_block.insert("Drive".into(), path_val("/"));
    user_img_part_block.insert("IdLabel".into(), str_val("DISK_IMG"));
    user_img_part_block.insert("IdType".into(), str_val("ext4"));
    user_img_part_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut user_img_part = Properties::new();
    user_img_part.insert(
        "Table".into(),
        path_val("/org/freedesktop/UDisks2/block_devices/loop2"),
    );
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/loop2p1"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), user_img_part_block),
            ("org.freedesktop.UDisks2.Partition".into(), user_img_part),
            (
                "org.freedesktop.UDisks2.Filesystem".into(),
                Properties::new(),
            ),
        ]),
    );

    // 5. Internal EFI system partition mounted at `/boot/efi` -> hidden and non-unmountable.
    let mut efi_block = Properties::new();
    efi_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/nvme0"),
    );
    efi_block.insert("IdLabel".into(), str_val("EFI"));
    efi_block.insert("IdType".into(), str_val("vfat"));
    efi_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut efi_fs = Properties::new();
    efi_fs.insert("MountPoints".into(), mount_val(&[b"/boot/efi"]));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/nvme0n1p1"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), efi_block),
            ("org.freedesktop.UDisks2.Filesystem".into(), efi_fs),
        ]),
    );

    // 6. Btrfs root partition sharing `/` alongside `/nix` and `/var` -> stays visible and protected.
    let mut btrfs_root_block = Properties::new();
    btrfs_root_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/nvme0"),
    );
    btrfs_root_block.insert("IdLabel".into(), str_val("nixos"));
    btrfs_root_block.insert("IdType".into(), str_val("btrfs"));
    btrfs_root_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut btrfs_root_fs = Properties::new();
    btrfs_root_fs.insert(
        "MountPoints".into(),
        mount_val(&[b"/var", b"/nix", b"/home", b"/"]),
    );
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/nvme0n1p2"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), btrfs_root_block),
            ("org.freedesktop.UDisks2.Filesystem".into(), btrfs_root_fs),
        ]),
    );

    // 7. Internal data partition mounted at `/snapshots` (not under `/snap`) -> visible and unmountable.
    let mut data_block = Properties::new();
    data_block.insert(
        "Drive".into(),
        path_val("/org/freedesktop/UDisks2/drives/nvme0"),
    );
    data_block.insert("IdLabel".into(), str_val("Data"));
    data_block.insert("IdType".into(), str_val("ext4"));
    data_block.insert("HintSystem".into(), OwnedValue::from(true));
    let mut data_fs = Properties::new();
    data_fs.insert("MountPoints".into(), mount_val(&[b"/snapshots"]));
    objects.insert(
        path("/org/freedesktop/UDisks2/block_devices/nvme0n1p3"),
        Interfaces::from([
            ("org.freedesktop.UDisks2.Block".into(), data_block),
            ("org.freedesktop.UDisks2.Filesystem".into(), data_fs),
        ]),
    );

    let snapshot = parse(&objects).await;

    let snap = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/loop0")
        .expect("snap loop volume");
    assert!(!snap.visible);
    assert!(snap.system_mount);
    assert!(!snap.can_unmount());

    let erofs = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/dm_2d9")
        .expect("virtual erofs volume");
    assert!(!erofs.visible);
    assert!(erofs.system_mount);
    assert!(!erofs.can_unmount());

    let user_iso = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/loop1")
        .expect("user ISO loop volume");
    assert!(user_iso.visible);
    assert!(!user_iso.system_mount);
    assert!(user_iso.can_unmount());

    let user_img = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/loop2p1")
        .expect("partition inside user loop disk image");
    assert!(user_img.visible);
    assert!(!user_img.system_mount);

    let efi = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/nvme0n1p1")
        .expect("EFI partition retained in snapshot for drive removal");
    assert!(!efi.visible);
    assert!(efi.system_mount);
    assert!(!efi.can_unmount());

    let btrfs_root = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/nvme0n1p2")
        .expect("btrfs root volume");
    assert!(btrfs_root.visible);
    assert!(btrfs_root.system_mount);
    assert!(!btrfs_root.can_unmount());

    let data = snapshot
        .volume_by_object("/org/freedesktop/UDisks2/block_devices/nvme0n1p3")
        .expect("internal data volume");
    assert!(data.visible);
    assert!(!data.system_mount);
    assert!(data.can_unmount());
}

#[test]
fn volume_icon_respects_lock_state_hints_and_drive_fallback() {
    use gds::ui::IconName;

    use super::{DeviceKind, Drive, Snapshot, Volume, VolumeId};
    use crate::entities::location::volume_icon;

    let snapshot = Snapshot {
        drives: vec![Drive {
            id: "drive-usb".into(),
            name: "USB Stick".into(),
            kind: DeviceKind::Usb,
            can_power_off: true,
            can_eject: false,
            sibling_id: None,
        }],
        volumes: Vec::new(),
    };
    let mut volume = Volume {
        id: VolumeId {
            stable: Some("uuid-1".into()),
            attachment: "sdb1".into(),
        },
        object: "/org/freedesktop/UDisks2/block_devices/sdb1".into(),
        drive: Some("drive-usb".into()),
        backing_encrypted: None,
        crypto_uuid: Some("uuid-1".into()),
        name: "Vault".into(),
        size: 1024,
        label: "Vault".into(),
        filesystem: "crypto_LUKS".into(),
        read_only: false,
        locked: true,
        mountable: false,
        system_mount: false,
        mount_points: Vec::new(),
        visible: true,
        hint_icon_name: Some("drive-optical".into()),
        hint_symbolic_icon_name: None,
    };

    // Locked volumes always display a lock icon even if HintIconName suggests another device.
    assert_eq!(volume_icon(&volume, &snapshot), IconName::Lock);

    // Unlocked volumes prioritize HintSymbolicIconName, then HintIconName.
    volume.locked = false;
    assert_eq!(volume_icon(&volume, &snapshot), IconName::Disc);

    volume.hint_symbolic_icon_name = Some("network-server-symbolic".into());
    assert_eq!(volume_icon(&volume, &snapshot), IconName::Server);

    volume.hint_symbolic_icon_name = Some("drive-removable-media-usb-symbolic".into());
    assert_eq!(volume_icon(&volume, &snapshot), IconName::Usb);

    volume.hint_symbolic_icon_name = Some("drive-harddisk-solidstate".into());
    assert_eq!(volume_icon(&volume, &snapshot), IconName::HardDrive);

    // Unknown custom icon hints fall back to the underlying Drive kind.
    volume.hint_symbolic_icon_name = Some("custom-theme-icon".into());
    volume.hint_icon_name = None;
    assert_eq!(volume_icon(&volume, &snapshot), IconName::Usb);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[tokio::test]
#[ignore = "requires UDisks and GDS_TEST_UDISKS_MOUNT set to the expected volume mount point"]
async fn live_udisks_reports_capacity_for_the_expected_mount() {
    let mount = PathBuf::from(
        std::env::var_os("GDS_TEST_UDISKS_MOUNT").expect("expected volume mount point"),
    );
    let mut snapshot = super::udisks::refresh()
        .await
        .expect("refresh UDisks volumes");
    snapshot
        .volumes
        .retain(|volume| volume.default_mount_point() == Some(mount.as_path()));
    let [volume] = snapshot.volumes.as_slice() else {
        panic!(
            "expected exactly one UDisks volume mounted at {}",
            mount.display()
        );
    };
    let mut usage = super::usage::UsageCache::default();
    let now = std::time::Instant::now();
    let [request]: [_; 1] = usage
        .requests(&snapshot, now)
        .try_into()
        .expect("one capacity request");
    let capacity = request.read().expect("read expected volume capacity");
    assert!(capacity.total > 0);
    usage.finish(request, Ok(capacity), now);
    assert_eq!(
        usage.get(&volume.id),
        Some(&super::usage::CapacityState::Ready(capacity))
    );
}

#[test]
fn volume_mount_selection_omits_hidden_system_submounts_and_drives_capacity_probes() {
    // 1. NixOS root (`["/nix/store", "/"]` in arbitrary UDisks2 order) strips `/nix/store`.
    let nixos_root =
        sample_mountable_snapshot(vec![PathBuf::from("/nix/store"), PathBuf::from("/")]);
    let root_vol = &nixos_root.volumes[0];
    assert_eq!(root_vol.browsable_mount_points(), vec![Path::new("/")]);
    assert_eq!(root_vol.default_mount_point(), Some(Path::new("/")));
    assert_eq!(
        root_vol.active_mount_point(Some(Path::new("/nix/store"))),
        Some(Path::new("/"))
    );

    // 2. Btrfs root with system submounts keeps only browsable mounts and defaults to `/`.
    let btrfs_root = sample_mountable_snapshot(vec![
        PathBuf::from("/var"),
        PathBuf::from("/nix"),
        PathBuf::from("/home"),
        PathBuf::from("/"),
    ]);
    let btrfs_vol = &btrfs_root.volumes[0];
    assert_eq!(
        btrfs_vol.browsable_mount_points(),
        vec![Path::new("/home"), Path::new("/")]
    );
    assert_eq!(btrfs_vol.default_mount_point(), Some(Path::new("/")));
    assert_eq!(
        btrfs_vol.active_mount_point(Some(Path::new("/home"))),
        Some(Path::new("/home"))
    );

    // 3. Multi-mount user disk preserves all user mounts, defaults to shallowest, honors preference.
    let multi_user = sample_mountable_snapshot(vec![
        PathBuf::from("/var/lib/libvirt/images"),
        PathBuf::from("/mnt/nvme1t8"),
        PathBuf::from("/mnt/nvme1t8"),
    ]);
    let multi_vol = &multi_user.volumes[0];
    assert_eq!(
        multi_vol.browsable_mount_points(),
        vec![
            Path::new("/var/lib/libvirt/images"),
            Path::new("/mnt/nvme1t8")
        ]
    );
    assert_eq!(
        multi_vol.default_mount_point(),
        Some(Path::new("/mnt/nvme1t8"))
    );
    assert_eq!(
        multi_vol.active_mount_point(Some(Path::new("/var/lib/libvirt/images"))),
        Some(Path::new("/var/lib/libvirt/images"))
    );

    // 4. Capacity probing skips a leading hidden runtime mount and probes the browsable mount.
    let mount = tempfile::tempdir().expect("browsable mount fixture");
    let snapshot = sample_mountable_snapshot(vec![
        PathBuf::from("/var/lib/docker/nonexistent-overlay"),
        mount.path().to_path_buf(),
    ]);
    let mut usage = super::usage::UsageCache::default();
    let now = std::time::Instant::now();
    let [request]: [_; 1] = usage
        .requests(&snapshot, now)
        .try_into()
        .expect("one capacity request");
    let capacity = request
        .read()
        .expect("capacity probe must target the browsable mount, not the hidden runtime prefix");
    assert!(capacity.total > 0);
}

fn sample_mountable_snapshot(mount_points: Vec<PathBuf>) -> super::Snapshot {
    use super::{DeviceKind, Drive, Snapshot, Volume, VolumeId};
    Snapshot {
        drives: vec![Drive {
            id: "/org/freedesktop/UDisks2/drives/usb0".into(),
            name: "USB Stick".into(),
            kind: DeviceKind::Usb,
            can_power_off: true,
            can_eject: false,
            sibling_id: None,
        }],
        volumes: vec![Volume {
            id: VolumeId {
                stable: Some("uuid-usb".into()),
                attachment: "0:0:2049:1".into(),
            },
            object: "/org/freedesktop/UDisks2/block_devices/sdb1".into(),
            drive: Some("/org/freedesktop/UDisks2/drives/usb0".into()),
            backing_encrypted: None,
            crypto_uuid: None,
            name: "Data".into(),
            size: 1024,
            label: "Data".into(),
            filesystem: "ext4".into(),
            read_only: false,
            locked: false,
            mountable: true,
            system_mount: false,
            mount_points,
            visible: true,
            hint_icon_name: None,
            hint_symbolic_icon_name: None,
        }],
    }
}

#[derive(Default)]
struct NotifyWaker {
    wakes: std::sync::Mutex<u64>,
    notify: std::sync::Condvar,
}

impl zgui::reactive::FrameWaker for NotifyWaker {
    fn wake(&self) {
        let mut wakes = self
            .wakes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *wakes += 1;
        self.notify.notify_all();
    }
}

impl NotifyWaker {
    fn wait_for<T>(&self, timeout: std::time::Duration, mut poll: impl FnMut() -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let seen = *self
                .wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let outcome = zgui::reactive::flush();
            if let Some(value) = poll() {
                return value;
            }
            if outcome.needs_another_frame {
                continue;
            }
            let mut wakes = self
                .wakes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while *wakes == seen {
                let remaining = deadline
                    .checked_duration_since(std::time::Instant::now())
                    .expect("UI frame waker timed out waiting for volume operation");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for volume operation"
                );
            }
        }
    }

    fn wait_until(&self, timeout: std::time::Duration, mut settled: impl FnMut() -> bool) {
        self.wait_for(timeout, || settled().then_some(()));
    }
}

#[test]
fn windows_share_unlock_lookups_only_within_the_same_volume_service() {
    use zgui::reactive::{Mounted, install};
    install().expect("UI runtime");
    let root = Mounted::new();
    root.with(|| {
        let volume = super::VolumeId {
            stable: None,
            attachment: "encrypted".into(),
        };
        let current = super::Service::with_snapshot(Default::default(), Default::default());
        let other_window = current.clone();
        let lookup = current.begin_unlock_lookup(&volume).unwrap();
        assert!(other_window.begin_unlock_lookup(&volume).is_none());
        let next = super::Service::with_snapshot(Default::default(), Default::default());
        let next_lookup = next.begin_unlock_lookup(&volume).unwrap();
        drop(lookup);
        assert!(other_window.begin_unlock_lookup(&volume).is_some());
        assert!(next.begin_unlock_lookup(&volume).is_none());
        drop(next_lookup);
        assert!(next.begin_unlock_lookup(&volume).is_some());
    });
    root.unmount();
}

#[cfg(unix)]
#[test]
fn completed_capacity_reads_leave_no_delivery_scopes() {
    use gds::{app::Gds, service::task_manager::Supervisor};
    use std::{sync::Arc, time::Duration};
    use zgui::reactive::{FrameWaker, Mounted, install, set_frame_waker};

    install().expect("install reactive runtime");
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(waker.clone() as Arc<dyn FrameWaker>);
    let supervisor = Supervisor::new(true).expect("inspected runtime");
    let root = Mounted::new();
    root.with(|| {
        let scope = supervisor.scope();
        let _gds = Gds::install(scope.clone());
        let mount = tempfile::tempdir().expect("test filesystem");
        let snapshot = sample_mountable_snapshot(vec![mount.path().to_owned()]);
        let volume = snapshot.volumes[0].id.clone();
        let service = super::Service::with_snapshot(scope.clone(), snapshot);
        let initial_count = scope.snapshot().scopes.len();

        service.refresh_capacity();
        waker.wait_until(Duration::from_secs(5), || {
            matches!(
                service.capacity(&volume),
                Some(super::usage::CapacityState::Ready(_))
            )
        });
        let after = scope.snapshot();
        assert_eq!(after.scopes.len(), initial_count);
        assert!(
            !after
                .tasks
                .iter()
                .any(|task| task.name == "Read filesystem capacity")
        );
    });
    root.unmount();
    supervisor.shutdown();
}

#[test]
fn operate_keeps_busy_guard_and_publishes_refresh_when_window_receiver_drops() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use gds::app::Gds;
    use gds::service::task_manager::Supervisor;
    use tokio::sync::oneshot;
    use zgui::reactive::{FrameWaker, Mounted, Owner, flush, install, set_frame_waker};

    use super::{DeviceAction, Error, Observation, OperateOutcome, OperationOutcome, Service};

    let _ = install();
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
    let supervisor = Supervisor::new(false).expect("start supervisor");
    let scope = supervisor.scope();
    let initial = sample_mountable_snapshot(Vec::new());
    let vol_id = initial.volumes[0].id.clone();
    let mounted_path = PathBuf::from("/run/media/test/Data");
    let refreshed = sample_mountable_snapshot(vec![mounted_path.clone()]);

    let (release_tx, release_rx) = oneshot::channel::<()>();

    let root = Mounted::new();
    let service = root.with(|| {
        let _app = Gds::install(scope.clone());
        let service = Service::with_snapshot(scope.clone(), initial);

        // Initiate operation from a child window owner, then immediately drop the receiver and
        // clean up the window owner while the app-scoped operation is still in flight.
        let window_owner = Owner::current().expect("root owner").child();
        let rx = window_owner.with(|| {
            let refreshed_clone = refreshed.clone();
            let mounted_clone = mounted_path.clone();
            service
                .operate_with(
                    DeviceAction::Mount(vol_id.clone()),
                    move |_exp, _act| async move {
                        let _ = release_rx.await;
                        (
                            OperationOutcome::Completed(OperateOutcome {
                                mount_point: Some(mounted_clone),
                                unlocked_object: None,
                            }),
                            Observation {
                                started: Instant::now(),
                                result: Ok(refreshed_clone),
                            },
                        )
                    },
                )
                .expect("start mount operation")
        });
        assert!(service.is_busy_untracked(&vol_id));
        drop(rx);
        window_owner.cleanup();
        flush();

        // Busy reservation must stay held and block overlapping operations after window close.
        assert!(
            service.is_busy_untracked(&vol_id),
            "closing initiating window must not drop BusyGuard while operation is still running"
        );
        let overlap = service.operate_with(DeviceAction::Mount(vol_id.clone()), |_, _| async {
            unreachable!("overlapping operation must be rejected as Busy")
        });
        assert!(matches!(overlap, Err(Error::Busy)));
        service
    });

    // Release the app-scoped operation and verify refreshed state is published and busy clears.
    let _ = release_tx.send(());
    root.with(|| {
        waker.wait_until(Duration::from_secs(5), || {
            !service.is_busy_untracked(&vol_id)
        });
        assert!(
            !service.is_busy_untracked(&vol_id),
            "BusyGuard must release once the app-scoped operation finishes"
        );
        assert_eq!(
            service
                .snapshot_untracked()
                .volume(&vol_id)
                .expect("volume present")
                .mount_points,
            vec![mounted_path]
        );
    });

    root.unmount();
    supervisor.shutdown();
}

#[test]
fn operate_preserves_completed_outcome_and_partial_progress_across_refresh_errors() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use gds::app::Gds;
    use gds::service::task_manager::Supervisor;
    use zgui::reactive::{FrameWaker, Mounted, install, set_frame_waker};

    use super::{
        CommittedProgress, DeviceAction, Error, Observation, OperateOutcome, OperationOutcome,
        Service,
    };

    let _ = install();
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
    let supervisor = Supervisor::new(false).expect("start supervisor");
    let scope = supervisor.scope();
    let initial = sample_mountable_snapshot(Vec::new());
    let vol_id = initial.volumes[0].id.clone();

    let root = Mounted::new();
    root.with(|| {
        let _app = Gds::install(scope.clone());
        let service = Service::with_snapshot(scope.clone(), initial);

        // 1. Succeeded operation followed by a failed refresh must stay Completed + refresh_error.
        let mut rx = service
            .operate_with(DeviceAction::Mount(vol_id.clone()), |_, _| async move {
                (
                    OperationOutcome::Completed(OperateOutcome {
                        mount_point: Some(PathBuf::from("/mnt/ok")),
                        unlocked_object: None,
                    }),
                    Observation {
                        started: Instant::now(),
                        result: Err(Error::Unavailable("bus lost".into())),
                    },
                )
            })
            .expect("start op");

        let report = waker.wait_for(Duration::from_secs(5), || rx.try_recv().ok());
        assert!(matches!(
            report.outcome,
            OperationOutcome::Completed(OperateOutcome {
                mount_point: Some(ref p),
                ..
            }) if p == Path::new("/mnt/ok")
        ));
        assert!(matches!(report.refresh_error, Some(Error::Unavailable(_))));

        // 2. Partial unlock (unlocked cleartext object + failed mount) preserves unlocked_object.
        let cleartext = "/org/freedesktop/UDisks2/block_devices/dm_2d0".to_owned();
        let cleartext_for_op = cleartext.clone();
        let mut rx2 = service
            .operate_with(
                DeviceAction::Mount(vol_id.clone()),
                move |_, _| async move {
                    (
                        OperationOutcome::Partial {
                            progress: CommittedProgress {
                                unlocked_object: Some(cleartext_for_op),
                                ..CommittedProgress::default()
                            },
                            error: Error::Operation("mount denied".into()),
                        },
                        Observation {
                            started: Instant::now(),
                            result: Ok(sample_mountable_snapshot(Vec::new())),
                        },
                    )
                },
            )
            .expect("start partial op");

        let report2 = waker.wait_for(Duration::from_secs(5), || rx2.try_recv().ok());
        assert!(matches!(
            report2.outcome,
            OperationOutcome::Partial { ref progress, .. }
                if progress.unlocked_object.as_deref() == Some(cleartext.as_str())
        ));
        assert!(report2.refresh_error.is_none());
    });

    root.unmount();
    supervisor.shutdown();
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn fail_with_progress_preserves_unmounted_and_locked_volumes() {
    use super::{CommittedProgress, Error, OperationOutcome, udisks::fail_with_progress};

    let empty = fail_with_progress(CommittedProgress::default(), Error::Disconnected);
    assert!(matches!(
        empty,
        OperationOutcome::Failed(Error::Disconnected)
    ));

    let partial = fail_with_progress(
        CommittedProgress {
            unlocked_object: None,
            unmounted: vec!["Data".into()],
            locked: vec!["Vault".into()],
        },
        Error::Unavailable("dbus gone".into()),
    );
    match partial {
        OperationOutcome::Partial { progress, error } => {
            assert_eq!(progress.unmounted, vec!["Data"]);
            assert_eq!(progress.locked, vec!["Vault"]);
            assert!(progress.summary().contains("unmounted: Data"));
            assert!(progress.summary().contains("locked: Vault"));
            assert!(matches!(error, Error::Unavailable(_)));
        }
        other => panic!("expected Partial, got {other:?}"),
    }
}
