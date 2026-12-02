use std::{
    fmt,
    path::{Path, PathBuf},
};

/// Mount subtrees reserved for OS, boot, package, or container runtimes.
const HIDDEN_SYSTEM_MOUNT_PREFIXES: &[&str] = &[
    "/boot",
    "/efi",
    "/nix",
    "/snap",
    "/var/snap",
    "/var/lib/snapd",
    "/var/lib/docker",
    "/var/lib/containers",
    "/var/lib/flatpak",
    "/run/snapd",
    "/run/live",
    "/run/archiso",
    "/run/initramfs",
    "/run/ostree",
    "/sysroot",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MountRole {
    /// Internal OS/runtime mount point: hidden from volume lists and non-unmountable.
    HiddenSystem,
    /// Primary browsable OS mount (`/` or home): visible, yet non-unmountable.
    VisibleSystem,
    /// Regular user/data mount point: visible and unmountable.
    User,
}

pub(super) fn classify_mount_point(path: &Path) -> MountRole {
    if matches!(
        path.to_str(),
        Some("/" | "/home" | "/usr/home" | "/var/home")
    ) {
        return MountRole::VisibleSystem;
    }
    if matches!(
        path.to_str(),
        Some("/usr" | "/var" | "/var/log" | "/var/cache" | "/var/tmp" | "/tmp" | "/etc" | "/rofs")
    ) || HIDDEN_SYSTEM_MOUNT_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
    {
        return MountRole::HiddenSystem;
    }
    MountRole::User
}

/// Stable identity, when the medium supplies one, plus the observed attachment.
/// The attachment prevents a newly inserted disk reusing a device node from
/// inheriting a tab. Neither field is a mount path.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct VolumeId {
    pub stable: Option<String>,
    pub attachment: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceKind {
    Disk,
    Usb,
    Optical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub can_power_off: bool,
    pub can_eject: bool,
    /// Drives sharing a USB enclosure must be treated as one removal scope.
    pub sibling_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub id: VolumeId,
    /// Backend routing only; never used as a persistent identity or row label.
    pub object: String,
    pub drive: Option<String>,
    /// UDisks2 object path of the encrypted backing block when this volume is an
    /// unlocked cleartext mapping (`Block.CryptoBackingDevice`).
    pub backing_encrypted: Option<String>,
    /// Stable encrypted-container UUID (`Block.IdUUID` of the LUKS device),
    /// preserved across both locked and unlocked states for keyring lookup/forget.
    pub crypto_uuid: Option<String>,
    pub name: String,
    pub size: u64,
    pub label: String,
    pub filesystem: String,
    pub read_only: bool,
    pub locked: bool,
    pub mountable: bool,
    /// Mounted as an active system location; it remains browsable.
    pub system_mount: bool,
    pub mount_points: Vec<PathBuf>,
    pub visible: bool,
    /// Optional FreeDesktop icon hint from `org.freedesktop.UDisks2.Block.HintIconName`.
    pub hint_icon_name: Option<String>,
    /// Optional symbolic FreeDesktop icon hint from `org.freedesktop.UDisks2.Block.HintSymbolicIconName`.
    pub hint_symbolic_icon_name: Option<String>,
}

impl Volume {
    pub fn can_set_label(&self) -> bool {
        self.mountable && !self.read_only && !self.locked
    }

    pub fn can_unmount(&self) -> bool {
        !self.system_mount && !self.mount_points.is_empty()
    }

    pub fn can_unlock(&self) -> bool {
        self.locked
    }

    pub fn can_lock(&self) -> bool {
        !self.locked && !self.system_mount && self.backing_encrypted.is_some()
    }

    pub fn preferred_icon_hint(&self) -> Option<&str> {
        self.hint_symbolic_icon_name
            .as_deref()
            .or(self.hint_icon_name.as_deref())
    }

    /// User-browsable mount points, omitting internal OS/runtime submounts
    /// (such as `/nix/store` or `/var/lib/docker/...`) whenever a primary or
    /// user mount is present. Falls back to all mount points if a hidden
    /// system volume is queried directly.
    pub fn browsable_mount_points(&self) -> Vec<&Path> {
        let mut visible = Vec::new();
        for mount in &self.mount_points {
            let path = mount.as_path();
            if classify_mount_point(path) != MountRole::HiddenSystem && !visible.contains(&path) {
                visible.push(path);
            }
        }
        if !visible.is_empty() {
            return visible;
        }
        let mut fallback = Vec::new();
        for mount in &self.mount_points {
            let path = mount.as_path();
            if !fallback.contains(&path) {
                fallback.push(path);
            }
        }
        fallback
    }

    /// Canonical default mount point: the shallowest browsable mount point,
    /// breaking ties lexicographically so UDisks2 enumeration order cannot
    /// shift capacity probes or default navigation targets.
    pub fn default_mount_point(&self) -> Option<&Path> {
        self.active_mount_point(None)
    }

    /// Active mount point, honoring `preferred` when it remains one of this
    /// volume's browsable mount points and falling back to [`Self::default_mount_point`].
    pub fn active_mount_point(&self, preferred: Option<&Path>) -> Option<&Path> {
        let candidates = self.browsable_mount_points();
        preferred
            .and_then(|target| candidates.iter().copied().find(|&mount| mount == target))
            .or_else(|| {
                candidates.into_iter().min_by(|left, right| {
                    left.components()
                        .count()
                        .cmp(&right.components().count())
                        .then_with(|| left.cmp(right))
                })
            })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub drives: Vec<Drive>,
    /// Includes hidden system volumes, so removing a drive cannot omit one.
    pub volumes: Vec<Volume>,
}

impl Snapshot {
    pub fn volume(&self, id: &VolumeId) -> Option<&Volume> {
        self.volumes.iter().find(|volume| &volume.id == id)
    }

    pub fn volume_by_object(&self, object: &str) -> Option<&Volume> {
        self.volumes.iter().find(|volume| volume.object == object)
    }

    pub fn drive(&self, id: &str) -> Option<&Drive> {
        self.drives.iter().find(|drive| drive.id == id)
    }

    pub fn removal_volumes(&self, action: &DeviceAction) -> Vec<&Volume> {
        let Some(volume) = self.volume(action.volume()) else {
            return Vec::new();
        };
        if matches!(
            action,
            DeviceAction::Mount(_)
                | DeviceAction::Unmount(_)
                | DeviceAction::Lock(_)
                | DeviceAction::Unlock { .. }
                | DeviceAction::SetLabel { .. }
        ) {
            return vec![volume];
        }
        let Some(drive) = volume.drive.as_deref().and_then(|id| self.drive(id)) else {
            return Vec::new();
        };
        self.volumes
            .iter()
            .filter(|volume| {
                volume
                    .drive
                    .as_deref()
                    .and_then(|id| self.drive(id))
                    .is_some_and(|candidate| {
                        candidate.id == drive.id
                            || (matches!(action, DeviceAction::PowerOff(_))
                                && drive.sibling_id.is_some()
                                && candidate.sibling_id == drive.sibling_id)
                    })
            })
            .collect()
    }
}

impl Snapshot {
    pub fn supports_removal(&self, action: &DeviceAction) -> bool {
        if !action.removes() {
            return false;
        }
        let members = self.removal_volumes(action);
        if members.is_empty() || members.iter().any(|volume| volume.system_mount) {
            return false;
        }
        let volume = members[0];
        let drive = volume.drive.as_deref().and_then(|id| self.drive(id));
        match action {
            DeviceAction::Unmount(_) => volume.can_unmount(),
            DeviceAction::Lock(_) => volume.can_lock(),
            DeviceAction::PowerOff(_) => {
                drive.is_some_and(|drive| drive.kind == DeviceKind::Usb && drive.can_power_off)
            }
            DeviceAction::Eject(_) => drive.is_some_and(|drive| drive.can_eject),
            DeviceAction::Mount(_)
            | DeviceAction::SetLabel { .. }
            | DeviceAction::Unlock { .. } => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OperateOutcome {
    pub mount_point: Option<PathBuf>,
    pub unlocked_object: Option<String>,
}

/// Side effects already committed by UDisks2 before a multi-step device workflow
/// encountered an error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommittedProgress {
    pub unlocked_object: Option<String>,
    pub unmounted: Vec<String>,
    pub locked: Vec<String>,
}

impl CommittedProgress {
    pub fn is_empty(&self) -> bool {
        self.unlocked_object.is_none() && self.unmounted.is_empty() && self.locked.is_empty()
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.unmounted.is_empty() {
            parts.push(format!("unmounted: {}", self.unmounted.join(", ")));
        }
        if !self.locked.is_empty() {
            parts.push(format!("locked: {}", self.locked.join(", ")));
        }
        if self.unlocked_object.is_some() {
            parts.push("unlocked".to_owned());
        }
        parts.join("; ")
    }
}

#[derive(Clone, Debug)]
pub enum OperationOutcome {
    Completed(OperateOutcome),
    Partial {
        progress: CommittedProgress,
        error: Error,
    },
    Failed(Error),
}

#[derive(Clone, Debug)]
pub struct OperationReport {
    pub outcome: OperationOutcome,
    pub refresh_error: Option<Error>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum DeviceAction {
    Mount(VolumeId),
    SetLabel {
        volume: VolumeId,
        label: String,
    },
    Unlock {
        volume: VolumeId,
        passphrase: String,
        mount_after: bool,
    },
    Lock(VolumeId),
    Unmount(VolumeId),
    PowerOff(VolumeId),
    Eject(VolumeId),
}

impl fmt::Debug for DeviceAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mount(id) => f.debug_tuple("Mount").field(id).finish(),
            Self::SetLabel { volume, label } => f
                .debug_struct("SetLabel")
                .field("volume", volume)
                .field("label", label)
                .finish(),
            Self::Unlock {
                volume,
                passphrase: _,
                mount_after,
            } => f
                .debug_struct("Unlock")
                .field("volume", volume)
                .field("passphrase", &"<redacted>")
                .field("mount_after", mount_after)
                .finish(),
            Self::Lock(id) => f.debug_tuple("Lock").field(id).finish(),
            Self::Unmount(id) => f.debug_tuple("Unmount").field(id).finish(),
            Self::PowerOff(id) => f.debug_tuple("PowerOff").field(id).finish(),
            Self::Eject(id) => f.debug_tuple("Eject").field(id).finish(),
        }
    }
}

impl DeviceAction {
    pub fn volume(&self) -> &VolumeId {
        match self {
            Self::Mount(id)
            | Self::Lock(id)
            | Self::Unmount(id)
            | Self::PowerOff(id)
            | Self::Eject(id) => id,
            Self::SetLabel { volume, .. } | Self::Unlock { volume, .. } => volume,
        }
    }

    pub fn removes(&self) -> bool {
        matches!(
            self,
            Self::Lock(_) | Self::Unmount(_) | Self::PowerOff(_) | Self::Eject(_)
        )
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[cfg_attr(
        target_os = "freebsd",
        error(
            "UDisks2 is unavailable. Enable dbus and bsdisks with a polkit authentication agent: {0}"
        )
    )]
    #[cfg_attr(
        not(target_os = "freebsd"),
        error(
            "UDisks2 is unavailable. Enable services.udisks2 and a polkit authentication agent: {0}"
        )
    )]
    Unavailable(String),
    #[error("this device is no longer connected, or its identity changed")]
    Disconnected,
    #[error("this device does not support the requested operation")]
    Unsupported,
    #[error("this encrypted volume must be unlocked before it can be mounted")]
    Locked,
    #[error("incorrect passphrase for this encrypted volume")]
    IncorrectPassphrase,
    #[error("a device operation is already in progress")]
    Busy,
    #[error("{0}")]
    Operation(String),
}
