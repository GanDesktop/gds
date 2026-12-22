//! Presentation metadata and collection groupings for saved and virtual locations.

use std::path::Path;

use gds::ui::{IconCandidates, IconName};

use super::api::places::{XdgUserDirSlot, XdgUserDirs};
use super::{Location, scheme::TagAddress, volumes};
use crate::entities::file::x::location::{DirectoryIcons, FileIcon};
use crate::shared::i18n;

impl XdgUserDirs {
    pub(super) fn icons(&self, home: Option<&Path>) -> DirectoryIcons {
        use XdgUserDirSlot as Slot;
        let mut icons = DirectoryIcons::default();
        if let Some(home) = home {
            icons.insert(
                home,
                IconName::House,
                &["user-home", "folder-home", "folder"],
            );
        }
        for (slot, base, candidates) in [
            (
                Slot::Desktop,
                IconName::Monitor,
                &["user-desktop", "folder-desktop", "folder"][..],
            ),
            (
                Slot::Documents,
                IconName::FileText,
                &["folder-documents", "folder"],
            ),
            (
                Slot::Downloads,
                IconName::FolderDown,
                &["folder-download", "folder-downloads", "folder"],
            ),
            (
                Slot::Pictures,
                IconName::Images,
                &["folder-pictures", "folder-images", "folder"],
            ),
            (
                Slot::Music,
                IconName::Music,
                &["folder-music", "folder-sound", "folder"],
            ),
            (Slot::Videos, IconName::Video, &["folder-videos", "folder"]),
            (
                Slot::Public,
                IconName::Users,
                &["folder-publicshare", "folder"],
            ),
            (
                Slot::Templates,
                IconName::LayoutTemplate,
                &["folder-templates", "folder"],
            ),
        ] {
            if let Some(path) = self.get(slot) {
                icons.insert(path, base, candidates);
            } else if self.use_default_names
                && let Some(home) = home
            {
                icons.insert(&home.join(slot.fallback_name()), base, candidates);
            }
        }
        icons
    }
}

/// Ordered FreeDesktop Icon Theme candidates for a storage volume, combining
/// lock state, UDisks2 `HintIconName` / `HintSymbolicIconName`, and physical drive kind.
pub(crate) fn volume_icon_candidates(
    volume: &volumes::Volume,
    snapshot: &volumes::Snapshot,
) -> IconCandidates {
    let mut list = IconCandidates::empty();
    if volume.locked {
        list.push("drive-harddisk-encrypted");
        return list;
    }
    if let Some(hint) = volume.hint_icon_name.as_deref() {
        list.push(hint.to_owned());
    }
    if let Some(hint) = volume.hint_symbolic_icon_name.as_deref() {
        list.push(hint.to_owned());
    }
    match volume
        .drive
        .as_deref()
        .and_then(|id| snapshot.drive(id))
        .map(|drive| drive.kind)
    {
        Some(volumes::DeviceKind::Usb) => {
            list.push("drive-removable-media-usb");
            list.push("drive-removable-media");
            list.push("media-removable");
            list.push("drive-harddisk");
        }
        Some(volumes::DeviceKind::Optical) => {
            list.push("drive-optical");
            list.push("media-optical");
        }
        _ => {
            list.push("drive-harddisk");
        }
    }
    list
}

/// Resolves the UI icon for a storage volume, prioritizing lock state, then
/// UDisks2 `HintSymbolicIconName` / `HintIconName`, then the physical drive kind.
pub(crate) fn volume_icon(volume: &volumes::Volume, snapshot: &volumes::Snapshot) -> IconName {
    if volume.locked {
        return IconName::Lock;
    }
    if let Some(hint) = volume.preferred_icon_hint()
        && let Some(mapped) = map_icon_hint(hint)
    {
        return mapped;
    }
    match volume
        .drive
        .as_deref()
        .and_then(|id| snapshot.drive(id))
        .map(|drive| drive.kind)
    {
        Some(volumes::DeviceKind::Usb) => IconName::Usb,
        Some(volumes::DeviceKind::Optical) => IconName::Disc,
        _ => IconName::HardDrive,
    }
}

fn map_icon_hint(hint: &str) -> Option<IconName> {
    let lower = hint.trim().to_ascii_lowercase();
    let base = lower.strip_suffix("-symbolic").unwrap_or(&lower);
    if base.is_empty() {
        return None;
    }
    if base.contains("optical")
        || base.contains("cdrom")
        || base.contains("dvd")
        || base.contains("disc")
    {
        return Some(IconName::Disc);
    }
    if base.contains("usb") {
        return Some(IconName::Usb);
    }
    if base.contains("network") || base.contains("server") || base.contains("remote") {
        return Some(IconName::Server);
    }
    if base.contains("encrypted") || base.contains("lock") {
        return Some(IconName::Lock);
    }
    if base.contains("harddisk")
        || base.contains("drive")
        || base.contains("flash")
        || base.contains("card")
        || base.contains("media")
        || base.contains("removable")
    {
        return Some(IconName::HardDrive);
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Collection {
    Tags,
    Recent,
    Favorites,
    Network,
    Trash,
    Volumes,
}

impl Collection {
    pub fn location(self) -> Location {
        match self {
            Self::Tags => Location::Tags(TagAddress::new("").expect("root tag address")),
            Self::Recent => Location::Recent,
            Self::Favorites => Location::Favorites,
            Self::Volumes => Location::Volumes,
            Self::Network => Location::Network,
            Self::Trash => Location::Trash,
        }
    }

    pub const fn label_id(self) -> &'static str {
        match self {
            Self::Tags => "tags-title",
            Self::Recent => "recent",
            Self::Favorites => "favorites",
            Self::Volumes => "volumes",
            Self::Network => "network",
            Self::Trash => "trash",
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Tags => IconName::Tag,
            Self::Recent => IconName::Clock,
            Self::Favorites => IconName::Star,
            Self::Volumes => IconName::HardDrive,
            Self::Network => IconName::Network,
            Self::Trash => IconName::Trash,
        }
    }

    pub fn icon_candidates(self) -> IconCandidates {
        match self {
            Self::Tags => IconCandidates::from(vec!["tag", "mail-label"]),
            Self::Recent => IconCandidates::from(vec!["document-open-recent", "folder-recent"]),
            Self::Favorites => {
                IconCandidates::from(vec!["starred", "emblem-favorite", "folder-favorites"])
            }
            Self::Volumes => IconCandidates::from(vec!["drive-harddisk", "computer"]),
            Self::Network => {
                IconCandidates::from(vec!["network-workgroup", "folder-remote", "network-server"])
            }
            Self::Trash => IconCandidates::from("user-trash"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LocationTarget {
    Home,
    Collection(Collection),
}

impl LocationTarget {
    pub const ALL: [Self; 7] = [
        Self::Home,
        Self::Collection(Collection::Tags),
        Self::Collection(Collection::Recent),
        Self::Collection(Collection::Favorites),
        Self::Collection(Collection::Volumes),
        Self::Collection(Collection::Network),
        Self::Collection(Collection::Trash),
    ];

    pub fn location(self, home: &Path) -> Location {
        match self {
            Self::Home => Location::from(home),
            Self::Collection(collection) => collection.location(),
        }
    }

    pub const fn label_id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Collection(collection) => collection.label_id(),
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Home => IconName::House,
            Self::Collection(collection) => collection.icon(),
        }
    }

    pub fn icon_candidates(self) -> IconCandidates {
        match self {
            Self::Home => IconCandidates::from(vec!["user-home", "folder-home"]),
            Self::Collection(collection) => collection.icon_candidates(),
        }
    }
}

impl Location {
    pub(crate) fn icon(&self) -> IconName {
        match self {
            Self::Directory(path) => FileIcon::directory_icon(Path::new(path)),
            Self::Remote(_) | Self::Network => IconName::Network,
            Self::Archive(address) => {
                if address.is_root() {
                    IconName::FileArchive
                } else {
                    IconName::Folder
                }
            }
            Self::Volume { .. } | Self::Volumes => IconName::HardDrive,
            Self::Tags(_) => IconName::Tag,
            Self::Recent => IconName::Clock,
            Self::Favorites => IconName::Star,
            Self::Trash => IconName::Trash,
        }
    }

    pub(crate) fn icon_candidates(&self) -> IconCandidates {
        match self {
            Self::Directory(path) => FileIcon::directory_icon_candidates(Path::new(path)),
            Self::Remote(_) => IconCandidates::from(vec!["folder-remote", "network-server"]),
            Self::Archive(address) => {
                if address.is_root() {
                    IconCandidates::from(vec![
                        "package-x-generic",
                        "application-zip",
                        "application-x-archive",
                    ])
                } else {
                    IconCandidates::from("folder")
                }
            }
            Self::Volume { .. } => IconCandidates::from("drive-harddisk"),
            Self::Volumes => Collection::Volumes.icon_candidates(),
            Self::Network => Collection::Network.icon_candidates(),
            Self::Tags(_) => Collection::Tags.icon_candidates(),
            Self::Recent => Collection::Recent.icon_candidates(),
            Self::Favorites => Collection::Favorites.icon_candidates(),
            Self::Trash => Collection::Trash.icon_candidates(),
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Tags(address) if !address.tag().is_empty() => address.label().to_owned(),
            Self::Tags(_) => i18n::text("tags-title"),
            Self::Remote(address) => address.name(),
            Self::Archive(address) => address.name(),
            Self::Directory(path) => Path::new(path)
                .file_name()
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned(),
            Self::Volume { relative, .. } if !relative.is_empty() => Path::new(relative)
                .file_name()
                .unwrap_or(relative)
                .to_string_lossy()
                .into_owned(),
            Self::Volume { .. } | Self::Volumes => i18n::text("volumes"),
            Self::Recent => i18n::text("recent"),
            Self::Favorites => i18n::text("favorites"),
            Self::Network => i18n::text("network"),
            Self::Trash => i18n::text("trash"),
        }
    }
}
