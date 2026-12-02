//! UDisks2 (`udisksd` on Linux, `bsdisks` on FreeBSD) ObjectManager discovery
//! and operations; no shell commands or application-owned mount table.
//! See https://storaged.org/doc/udisks2-api/.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

use futures_lite::{StreamExt, future};
use tokio::sync::mpsc::Sender;
use zbus::{
    Connection, MatchRule, MessageStream, Proxy,
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use super::Observation;
use super::model::{MountRole, classify_mount_point};
use super::*;

const DESTINATION: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";
const LOOP: &str = "org.freedesktop.UDisks2.Loop";
const PARTITION: &str = "org.freedesktop.UDisks2.Partition";
const RETRY_DELAY: Duration = Duration::from_secs(3);
const RESYNC_INTERVAL: Duration = Duration::from_secs(10);
const OPERATION_TIMEOUT: Duration = Duration::from_secs(120);
const UNLOCK_SETTLE_INTERVAL: Duration = Duration::from_millis(50);
const UNLOCK_MOUNT_POLL_ATTEMPTS: usize = 60;
const UNLOCK_SETTLE_POLL_ATTEMPTS: usize = 20;

/// Read-only image filesystems that do not represent regular user storage when
/// detached from a physical drive and not set up by a non-root user.
const VIRTUAL_IMAGE_FILESYSTEMS: &[&str] = &["squashfs", "erofs"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopRole {
    /// Not backed by a loop device.
    None,
    /// Loop device attached by a non-root user via UDisks2 (e.g. ISO or disk image).
    User,
    /// Loop device created by root or outside UDisks2 (e.g. Snap, sysext, live `/rofs`).
    System,
}

pub(super) type Properties = HashMap<String, OwnedValue>;
pub(super) type Interfaces = HashMap<String, Properties>;
pub(super) type Objects = HashMap<OwnedObjectPath, Interfaces>;

fn text(properties: &Properties, key: &str) -> String {
    properties
        .get(key)
        .and_then(|value| <&str>::try_from(value).ok())
        .unwrap_or_default()
        .to_owned()
}

fn flag(properties: &Properties, key: &str) -> bool {
    properties
        .get(key)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or_default()
}

fn number(properties: &Properties, key: &str) -> u64 {
    properties
        .get(key)
        .and_then(|value| u64::try_from(value).ok())
        .unwrap_or_default()
}

fn u32_prop(properties: &Properties, key: &str) -> Option<u32> {
    properties
        .get(key)
        .and_then(|value| u32::try_from(value).ok())
}

fn find_object<'a>(objects: &'a Objects, id: &str) -> Option<&'a Interfaces> {
    objects
        .iter()
        .find(|(object_path, _)| object_path.as_str() == id)
        .map(|(_, interfaces)| interfaces)
}

fn direct_or_partition_loop<'a>(
    objects: &'a Objects,
    interfaces: &'a Interfaces,
) -> Option<&'a Properties> {
    interfaces.get(LOOP).or_else(|| {
        let table_id = interfaces
            .get(PARTITION)
            .and_then(|partition| object(partition, "Table"))?;
        find_object(objects, &table_id)?.get(LOOP)
    })
}

fn classify_loop(
    objects: &Objects,
    interfaces: &Interfaces,
    backing_interfaces: Option<&Interfaces>,
) -> LoopRole {
    let Some(loop_props) = direct_or_partition_loop(objects, interfaces).or_else(|| {
        backing_interfaces.and_then(|backing| direct_or_partition_loop(objects, backing))
    }) else {
        return LoopRole::None;
    };
    // https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Loop.html#gdbus-property-org-freedesktop-UDisks2-Loop.SetupByUID
    // `SetupByUID` is 0 for loop devices created by root or outside UDisks2 (e.g. snapd, losetup).
    if u32_prop(loop_props, "SetupByUID").is_some_and(|uid| uid != 0) {
        LoopRole::User
    } else {
        LoopRole::System
    }
}

fn object(properties: &Properties, key: &str) -> Option<String> {
    let path = properties
        .get(key)
        .and_then(|value| <&zbus::zvariant::ObjectPath>::try_from(value).ok())?;
    (path.as_str() != "/").then(|| path.to_string())
}

fn mounts(properties: &Properties) -> Vec<PathBuf> {
    properties
        .get("MountPoints")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| Vec::<Vec<u8>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|mut bytes| {
            if bytes.last() == Some(&0) {
                bytes.pop();
            }
            let path = PathBuf::from(OsString::from_vec(bytes));
            path.is_absolute().then_some(path)
        })
        .collect()
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn is_usb_drive(drive: &Properties) -> bool {
    text(drive, "ConnectionBus") == "usb" || text(drive, "bsdisks_ConnectionBus") == "usb"
}

async fn device_kernel_identity(block: &Properties, device_number: u64) -> u64 {
    #[cfg(target_os = "linux")]
    {
        let _ = block;
        let sysfs = format!(
            "/sys/dev/block/{}:{}",
            rustix::fs::major(device_number),
            rustix::fs::minor(device_number)
        );
        // kernfs gives a newly attached block object a new inode even if Linux
        // reuses its major/minor pair. This also covers devices without a Drive.
        tokio::fs::metadata(sysfs)
            .await
            .map(|metadata| metadata.ino())
            .unwrap_or_default()
    }
    #[cfg(target_os = "freebsd")]
    {
        let _ = device_number;
        let Some(mut bytes) = block
            .get("Device")
            .and_then(|value| value.try_clone().ok())
            .and_then(|value| Vec::<u8>::try_from(value).ok())
        else {
            return 0;
        };
        if bytes.last() == Some(&0) {
            bytes.pop();
        }
        let dev_path = PathBuf::from(OsString::from_vec(bytes));
        tokio::fs::metadata(dev_path)
            .await
            .map(|metadata| metadata.ino())
            .unwrap_or_default()
    }
}

pub(super) async fn parse(objects: &Objects) -> Snapshot {
    let mut snapshot = Snapshot::default();
    for (path, interfaces) in objects {
        let Some(drive) = interfaces.get(DRIVE) else {
            continue;
        };
        let optical = flag(drive, "Optical") || text(drive, "Media").starts_with("optical");
        snapshot.drives.push(Drive {
            id: path.to_string(),
            name: [text(drive, "Vendor"), text(drive, "Model")]
                .join(" ")
                .trim()
                .to_owned(),
            kind: if optical {
                DeviceKind::Optical
            } else if is_usb_drive(drive) {
                DeviceKind::Usb
            } else {
                DeviceKind::Disk
            },
            can_power_off: flag(drive, "CanPowerOff"),
            can_eject: flag(drive, "Ejectable"),
            sibling_id: nonempty(text(drive, "SiblingId")),
        });
    }
    for (path, interfaces) in objects {
        let Some(block) = interfaces.get(BLOCK) else {
            continue;
        };
        let filesystem = interfaces.get(FILESYSTEM);
        let locked = interfaces.contains_key(ENCRYPTED)
            && !objects.values().any(|candidate| {
                candidate
                    .get(BLOCK)
                    .and_then(|block| object(block, "CryptoBackingDevice"))
                    .as_deref()
                    == Some(path.as_str())
            });
        let backing_encrypted = object(block, "CryptoBackingDevice");
        let backing_interfaces = backing_encrypted
            .as_deref()
            .and_then(|id| find_object(objects, id));
        let backing_block = backing_interfaces.and_then(|ifaces| ifaces.get(BLOCK));
        let drive_id = object(block, "Drive")
            .or_else(|| backing_block.and_then(|backing| object(backing, "Drive")));
        let drive_properties = drive_id
            .as_deref()
            .and_then(|id| find_object(objects, id))
            .and_then(|ifaces| ifaces.get(DRIVE));
        let drive = drive_id.as_deref().and_then(|id| snapshot.drive(id));
        let optical_media = drive.is_some_and(|drive| drive.kind == DeviceKind::Optical)
            && drive_properties.is_some_and(|drive| flag(drive, "MediaAvailable"));
        if filesystem.is_none() && !locked && !optical_media {
            continue;
        }
        let mount_points = filesystem.map(mounts).unwrap_or_default();
        let removable = drive_properties.is_some_and(|drive| {
            if drive.contains_key("bsdisks_IsHotpluggable") {
                flag(drive, "bsdisks_IsHotpluggable") || is_usb_drive(drive)
            } else {
                flag(drive, "Removable") || flag(drive, "MediaRemovable") || is_usb_drive(drive)
            }
        });
        let empty_optical = drive.is_some_and(|drive| drive.kind == DeviceKind::Optical)
            && drive_properties.is_some_and(|drive| !flag(drive, "MediaAvailable"));
        let loop_role = classify_loop(objects, interfaces, backing_interfaces);
        let filesystem_type = text(block, "IdType");
        let virtual_image_fs = drive_id.is_none()
            && loop_role != LoopRole::User
            && VIRTUAL_IMAGE_FILESYSTEMS.contains(&filesystem_type.as_str());
        let has_system_mount = mount_points
            .iter()
            .any(|path| classify_mount_point(path) != MountRole::User);
        let only_hidden_system_mounts = !mount_points.is_empty()
            && mount_points
                .iter()
                .all(|path| classify_mount_point(path) == MountRole::HiddenSystem);
        let has_visible_mount = !mount_points.is_empty() && !only_hidden_system_mounts;
        let system_mount = has_system_mount || loop_role == LoopRole::System || virtual_image_fs;
        let size = number(block, "Size");
        let name = [
            text(block, "HintName"),
            text(block, "IdLabel"),
            backing_block
                .map(|backing| text(backing, "HintName"))
                .unwrap_or_default(),
            drive.map(|drive| drive.name.clone()).unwrap_or_default(),
        ]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{:.1} GB", size as f64 / 1_000_000_000.));
        let uuid = nonempty(text(block, "IdUUID"));
        let backing_uuid = backing_block.and_then(|backing| nonempty(text(backing, "IdUUID")));
        let crypto_uuid = if locked { uuid.clone() } else { backing_uuid };
        let hint_icon_name = nonempty(text(block, "HintIconName"))
            .or_else(|| backing_block.and_then(|backing| nonempty(text(backing, "HintIconName"))));
        let hint_symbolic_icon_name = nonempty(text(block, "HintSymbolicIconName")).or_else(|| {
            backing_block.and_then(|backing| nonempty(text(backing, "HintSymbolicIconName")))
        });
        let hint_system = flag(block, "HintSystem")
            && backing_block.is_none_or(|backing| flag(backing, "HintSystem"));
        let partition_uuid = interfaces
            .get(PARTITION)
            .and_then(|partition| nonempty(text(partition, "UUID")));
        let physical = drive_properties.and_then(|drive| {
            [text(drive, "WWN"), text(drive, "Serial"), text(drive, "Id")]
                .into_iter()
                .find(|id| !id.is_empty())
        });
        // UUID alone is useful only if unique in the snapshot; reconnect() also
        // checks that. Physical identity distinguishes cloned media when present.
        let stable = uuid
            .or(partition_uuid)
            .map(|volume| format!("{}:{volume}", physical.unwrap_or_default()));
        let detected = drive_properties
            .map(|drive| number(drive, "TimeDetected"))
            .unwrap_or_default();
        let media = drive_properties
            .map(|drive| number(drive, "TimeMediaDetected"))
            .unwrap_or_default();
        let device_number = number(block, "DeviceNumber");
        let kernel_identity = device_kernel_identity(block, device_number).await;
        let attachment = format!("{detected}:{media}:{device_number}:{kernel_identity}");
        let visible = !flag(block, "HintIgnore")
            && !empty_optical
            && loop_role != LoopRole::System
            && !virtual_image_fs
            && !only_hidden_system_mounts
            && (removable || loop_role == LoopRole::User || !hint_system || has_visible_mount);
        snapshot.volumes.push(Volume {
            id: VolumeId { stable, attachment },
            object: path.to_string(),
            drive: drive_id,
            backing_encrypted,
            crypto_uuid,
            name,
            size,
            label: text(block, "IdLabel"),
            filesystem: filesystem_type,
            read_only: flag(block, "ReadOnly"),
            locked,
            mountable: filesystem.is_some(),
            system_mount,
            mount_points,
            visible,
            hint_icon_name,
            hint_symbolic_icon_name,
        });
    }
    snapshot.drives.sort_by(|a, b| a.id.cmp(&b.id));
    snapshot.volumes.sort_by(|a, b| a.object.cmp(&b.object));
    snapshot
}

/// # Errors
/// Reports unavailable D-Bus/UDisks2 or invalid ObjectManager replies.
async fn read(connection: &Connection) -> Result<Snapshot, Error> {
    let proxy = Proxy::new(
        connection,
        DESTINATION,
        ROOT,
        "org.freedesktop.DBus.ObjectManager",
    )
    .await
    .map_err(unavailable)?;
    let objects: Objects = proxy
        .call("GetManagedObjects", &())
        .await
        .map_err(unavailable)?;
    Ok(parse(&objects).await)
}

fn unavailable(error: zbus::Error) -> Error {
    Error::Unavailable(error.to_string())
}

/// # Errors
/// Returns a service error when the system bus or UDisks2 cannot be queried.
pub(super) async fn refresh() -> Result<Snapshot, Error> {
    let connection = Connection::system().await.map_err(unavailable)?;
    read(&connection).await
}

pub(super) async fn watch(sender: Sender<Observation>) {
    while !sender.is_closed() {
        if let Err(error) = watch_connection(&sender).await
            && sender
                .send(Observation {
                    started: std::time::Instant::now(),
                    result: Err(error),
                })
                .await
                .is_err()
        {
            return;
        }
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

/// # Errors
/// Exits on a lost bus connection; the caller reports it and retries.
async fn watch_connection(sender: &Sender<Observation>) -> Result<(), Error> {
    let connection = Connection::system().await.map_err(unavailable)?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .path_namespace(ROOT)
        .map_err(unavailable)?
        .build();
    // Subscribe before enumeration to avoid losing an insertion between them.
    let mut signals = MessageStream::for_match_rule(rule, &connection, Some(256))
        .await
        .map_err(unavailable)?;
    loop {
        let started = std::time::Instant::now();
        let result = read(&connection).await;
        match result {
            Ok(snapshot) => {
                if sender
                    .send(Observation {
                        started,
                        result: Ok(snapshot),
                    })
                    .await
                    .is_err()
                {
                    return Ok(());
                }
            }
            Err(error) => return Err(error),
        }
        // Periodic resync also detects service restarts, even if its last event
        // was NameOwnerChanged outside UDisks2's object namespace.
        let signal = future::or(async { Some(signals.next().await) }, async {
            tokio::time::sleep(RESYNC_INTERVAL).await;
            None
        })
        .await;
        match signal {
            None | Some(Some(Ok(_))) => {}
            Some(Some(Err(error))) => return Err(unavailable(error)),
            Some(None) => return Err(Error::Unavailable("system bus disconnected".into())),
        }
    }
}

/// Execute a device action on UDisks2, preserving any committed side effects on partial failure.
/// The service always refreshes after this call, including on failure or partial progress.
pub(super) async fn operate(expected: Snapshot, action: DeviceAction) -> OperationOutcome {
    let builder = match zbus::connection::Builder::system() {
        Ok(builder) => builder,
        Err(error) => return OperationOutcome::Failed(unavailable(error)),
    };
    let connection = match builder.method_timeout(OPERATION_TIMEOUT).build().await {
        Ok(connection) => connection,
        Err(error) => return OperationOutcome::Failed(unavailable(error)),
    };
    operate_on(&connection, expected, action).await
}

async fn operate_on(
    connection: &Connection,
    expected: Snapshot,
    action: DeviceAction,
) -> OperationOutcome {
    let current = match read(connection).await {
        Ok(snapshot) => snapshot,
        Err(error) => return OperationOutcome::Failed(error),
    };
    let Some(volume) = current.volume(action.volume()) else {
        return OperationOutcome::Failed(Error::Disconnected);
    };
    let Some(old) = expected.volume(action.volume()) else {
        return OperationOutcome::Failed(Error::Disconnected);
    };
    if volume.object != old.object {
        return OperationOutcome::Failed(Error::Disconnected);
    }
    if let DeviceAction::SetLabel { label, .. } = &action {
        if !volume.can_set_label() {
            return OperationOutcome::Failed(Error::Unsupported);
        }
        // https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Filesystem.html#gdbus-method-org-freedesktop-UDisks2-Filesystem.SetLabel
        let proxy =
            match Proxy::new(connection, DESTINATION, volume.object.as_str(), FILESYSTEM).await {
                Ok(proxy) => proxy,
                Err(error) => return OperationOutcome::Failed(unavailable(error)),
            };
        let result: Result<(), _> = proxy
            .call("SetLabel", &(label.as_str(), HashMap::<&str, Value>::new()))
            .await;
        return match result {
            Ok(()) => OperationOutcome::Completed(OperateOutcome::default()),
            Err(error) => OperationOutcome::Failed(operation_error(error)),
        };
    }
    if let DeviceAction::Unlock {
        passphrase,
        mount_after,
        ..
    } = &action
    {
        if !volume.can_unlock() {
            return OperationOutcome::Failed(Error::Unsupported);
        }
        // https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Encrypted.html#gdbus-method-org-freedesktop-UDisks2-Encrypted.Unlock
        let proxy =
            match Proxy::new(connection, DESTINATION, volume.object.as_str(), ENCRYPTED).await {
                Ok(proxy) => proxy,
                Err(error) => return OperationOutcome::Failed(unavailable(error)),
            };
        let cleartext: OwnedObjectPath = match proxy
            .call(
                "Unlock",
                &(passphrase.as_str(), HashMap::<&str, Value>::new()),
            )
            .await
        {
            Ok(path) => path,
            Err(error) => return OperationOutcome::Failed(classify_unlock_error(error)),
        };
        let cleartext_object = cleartext.to_string();
        return match settle_and_mount_cleartext(connection, &cleartext_object, *mount_after).await {
            Ok(mount_point) => OperationOutcome::Completed(OperateOutcome {
                mount_point,
                unlocked_object: Some(cleartext_object),
            }),
            Err(error) => OperationOutcome::Partial {
                progress: CommittedProgress {
                    unlocked_object: Some(cleartext_object),
                    ..CommittedProgress::default()
                },
                error,
            },
        };
    }
    if let DeviceAction::Mount(_) = action {
        if let Some(path) = volume.default_mount_point() {
            return OperationOutcome::Completed(OperateOutcome {
                mount_point: Some(path.to_path_buf()),
                unlocked_object: None,
            });
        }
        if volume.locked {
            return OperationOutcome::Failed(Error::Locked);
        }
        if !volume.mountable {
            return OperationOutcome::Failed(Error::Unsupported);
        }
        let proxy =
            match Proxy::new(connection, DESTINATION, volume.object.as_str(), FILESYSTEM).await {
                Ok(proxy) => proxy,
                Err(error) => return OperationOutcome::Failed(unavailable(error)),
            };
        let path: String = match proxy.call("Mount", &(HashMap::<&str, Value>::new(),)).await {
            Ok(path) => path,
            Err(error) => return OperationOutcome::Failed(operation_error(error)),
        };
        return OperationOutcome::Completed(OperateOutcome {
            mount_point: Some(PathBuf::from(path)),
            unlocked_object: None,
        });
    }
    if !current.supports_removal(&action) {
        return OperationOutcome::Failed(Error::Unsupported);
    }
    let drive = volume.drive.as_deref().and_then(|id| current.drive(id));
    let members: Vec<Volume> = current
        .removal_volumes(&action)
        .into_iter()
        .cloned()
        .collect();
    if members
        .iter()
        .any(|member| expected.volume(&member.id).is_none())
    {
        return OperationOutcome::Failed(Error::Disconnected);
    }
    let mut progress = CommittedProgress::default();
    for member in &members {
        if member.mount_points.is_empty() {
            continue;
        }
        let latest = match read(connection).await {
            Ok(snapshot) => snapshot,
            Err(error) => return fail_with_progress(progress, error),
        };
        if !latest
            .volume(&member.id)
            .is_some_and(|volume| volume.object == member.object)
        {
            return fail_with_progress(progress, Error::Disconnected);
        }
        let proxy =
            match Proxy::new(connection, DESTINATION, member.object.as_str(), FILESYSTEM).await {
                Ok(proxy) => proxy,
                Err(error) => return fail_with_progress(progress, unavailable(error)),
            };
        let result: Result<(), _> = proxy
            .call("Unmount", &(HashMap::<&str, Value>::new(),))
            .await;
        if let Err(error) = result {
            return fail_with_progress(
                progress,
                Error::Operation(format!("{}: {error}", member.name)),
            );
        }
        progress.unmounted.push(member.name.clone());
    }
    let should_lock = matches!(
        action,
        DeviceAction::Lock(_) | DeviceAction::PowerOff(_) | DeviceAction::Eject(_)
    );
    let mut locked_backing = HashSet::new();
    if should_lock {
        for member in &members {
            let Some(backing) = member.backing_encrypted.as_deref() else {
                continue;
            };
            if !locked_backing.insert(backing.to_owned()) {
                continue;
            }
            // https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Encrypted.html#gdbus-method-org-freedesktop-UDisks2-Encrypted.Lock
            let proxy = match Proxy::new(connection, DESTINATION, backing, ENCRYPTED).await {
                Ok(proxy) => proxy,
                Err(error) => return fail_with_progress(progress, unavailable(error)),
            };
            let result: Result<(), _> = proxy.call("Lock", &(HashMap::<&str, Value>::new(),)).await;
            if let Err(error) = result {
                return fail_with_progress(
                    progress,
                    Error::Operation(format!("{}: {error}", member.name)),
                );
            }
            progress.locked.push(member.name.clone());
        }
    }
    let method = match action {
        DeviceAction::PowerOff(_) => Some("PowerOff"),
        DeviceAction::Eject(_) => Some("Eject"),
        _ => None,
    };
    if let Some(method) = method {
        let latest = match read(connection).await {
            Ok(snapshot) => snapshot,
            Err(error) => return fail_with_progress(progress, error),
        };
        let Some(drive) = drive else {
            return fail_with_progress(progress, Error::Unsupported);
        };
        if !drive_scope_matches_before_removal(&latest, &expected, &action, drive, &locked_backing)
        {
            return fail_with_progress(progress, Error::Disconnected);
        }
        let proxy = match Proxy::new(connection, DESTINATION, drive.id.as_str(), DRIVE).await {
            Ok(proxy) => proxy,
            Err(error) => return fail_with_progress(progress, unavailable(error)),
        };
        let result: Result<(), _> = proxy.call(method, &(HashMap::<&str, Value>::new(),)).await;
        if let Err(error) = result {
            return fail_with_progress(progress, operation_error(error));
        }
    }
    OperationOutcome::Completed(OperateOutcome::default())
}

async fn settle_and_mount_cleartext(
    connection: &Connection,
    cleartext_object: &str,
    mount_after: bool,
) -> Result<Option<PathBuf>, Error> {
    let attempts = if mount_after {
        UNLOCK_MOUNT_POLL_ATTEMPTS
    } else {
        UNLOCK_SETTLE_POLL_ATTEMPTS
    };
    let mut settled_mountable = false;
    for attempt in 0..attempts {
        if attempt > 0 {
            tokio::time::sleep(UNLOCK_SETTLE_INTERVAL).await;
        }
        let snapshot = read(connection).await?;
        if let Some(cleartext) = snapshot
            .volumes
            .iter()
            .find(|volume| volume.object == cleartext_object)
        {
            if !mount_after {
                return Ok(cleartext.default_mount_point().map(Path::to_path_buf));
            }
            if let Some(path) = cleartext.default_mount_point() {
                return Ok(Some(path.to_path_buf()));
            }
            if cleartext.mountable {
                settled_mountable = true;
                break;
            }
        }
    }
    if !mount_after || !settled_mountable {
        return Ok(None);
    }
    let proxy = Proxy::new(connection, DESTINATION, cleartext_object, FILESYSTEM)
        .await
        .map_err(unavailable)?;
    let path: String = proxy
        .call("Mount", &(HashMap::<&str, Value>::new(),))
        .await
        .map_err(operation_error)?;
    Ok(Some(PathBuf::from(path)))
}

fn drive_scope_matches_before_removal(
    latest: &Snapshot,
    expected: &Snapshot,
    action: &DeviceAction,
    drive: &Drive,
    locked_backing: &HashSet<String>,
) -> bool {
    if locked_backing.is_empty() {
        return latest.volume(action.volume()).is_some()
            && latest
                .removal_volumes(action)
                .iter()
                .all(|volume| expected.volume(&volume.id).is_some());
    }
    let Some(latest_drive) = latest.drive(&drive.id) else {
        return false;
    };
    let include_siblings = matches!(action, DeviceAction::PowerOff(_));
    latest
        .volumes
        .iter()
        .filter(|volume| {
            volume
                .drive
                .as_deref()
                .and_then(|id| latest.drive(id))
                .is_some_and(|candidate| {
                    candidate.id == latest_drive.id
                        || (include_siblings
                            && latest_drive.sibling_id.is_some()
                            && candidate.sibling_id == latest_drive.sibling_id)
                })
        })
        .all(|volume| {
            expected.volume(&volume.id).is_some()
                || (volume.locked && locked_backing.contains(&volume.object))
        })
}

pub(super) fn classify_unlock_error(error: zbus::Error) -> Error {
    if let zbus::Error::MethodError(ref name, ref detail, _) = error
        && is_incorrect_passphrase_dbus_error(name.as_str(), detail.as_deref().unwrap_or_default())
    {
        return Error::IncorrectPassphrase;
    }
    operation_error(error)
}

pub(super) fn is_incorrect_passphrase_dbus_error(name: &str, detail: &str) -> bool {
    if name.contains("NotAuthorized") {
        return false;
    }
    let detail_lower = detail.to_ascii_lowercase();
    detail_lower.contains("no key available")
        || detail_lower.contains("incorrect passphrase")
        || detail_lower.contains("wrong passphrase")
        || detail_lower.contains("bad passphrase")
        || (name == "org.freedesktop.UDisks2.Error.Failed"
            && detail_lower.contains("operation not permitted")
            && (detail_lower.contains("activate device")
                || detail_lower.contains("unlocking")
                || detail_lower.contains("passphrase")
                || detail_lower.contains("luks")))
}

fn operation_error(error: zbus::Error) -> Error {
    Error::Operation(error.to_string())
}

pub(super) fn fail_with_progress(progress: CommittedProgress, error: Error) -> OperationOutcome {
    if progress.is_empty() {
        OperationOutcome::Failed(error)
    } else {
        OperationOutcome::Partial { progress, error }
    }
}
