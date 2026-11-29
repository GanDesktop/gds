//! File icons shared by the file table, grid tiles, status rows, and drag preview.
//!
//! Icon choice is presentation only. A symbolic link keeps `EntryKind::SymbolicLink`
//! so drops, renames and deletions still act on the link, while its icon shows the
//! target category with a small link badge. Only a missing target uses the
//! broken-chain icon; an uninspectable target keeps a link badge of its own.

use std::{path::Path, sync::OnceLock};

use directories::{BaseDirs, UserDirs};
use gds::ui::{IconCandidates, IconName};

use crate::entities::file::directory::{
    ContentCategory, ContentType, DesktopEntryIconInfo, DesktopEntryInfo, DesktopLauncherKind,
    Entry, EntryKind, LinkTarget, mime_icon_candidates,
};

/// Icon for one entry: a base icon plus an optional corner badge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileIcon {
    base: IconName,
    badge: Option<IconName>,
}

impl FileIcon {
    /// Icon describing `entry`, using its target for symbolic links.
    pub(crate) fn for_entry(entry: &Entry) -> Self {
        if let Some(info) = entry.desktop_entry()
            && info.trust.is_trusted()
        {
            let base = Self::desktop_launcher_icon(info);
            return if entry.kind == EntryKind::SymbolicLink {
                Self::badged(base, IconName::Link)
            } else {
                Self::plain(base)
            };
        }
        match entry.kind {
            EntryKind::Directory => Self::plain(Self::directory_icon(&entry.path)),
            EntryKind::File => Self::for_content(entry.details.content.as_ref()),
            EntryKind::SymbolicLink => Self::for_link(entry),
            EntryKind::Other => Self::plain(IconName::File),
            EntryKind::Unknown => Self::plain(IconName::FileQuestionMark),
        }
    }

    fn desktop_launcher_icon(info: &DesktopEntryInfo) -> IconName {
        match &info.kind {
            DesktopLauncherKind::Application { .. } => IconName::Play,
            DesktopLauncherKind::Link => {
                if info.target_preview.starts_with("http://")
                    || info.target_preview.starts_with("https://")
                {
                    IconName::Globe
                } else {
                    IconName::ExternalLink
                }
            }
        }
    }

    /// Whether `entry` displays with directory styling (directories and resolved directory links).
    pub(crate) fn is_directory(entry: &Entry) -> bool {
        entry.kind == EntryKind::Directory
            || (entry.kind == EntryKind::SymbolicLink
                && entry.details.target.as_ref().is_some_and(|target| {
                    matches!(
                        target,
                        LinkTarget::Resolved {
                            kind: EntryKind::Directory,
                            ..
                        }
                    )
                }))
    }

    /// Icon for a drag that carries several entries.
    pub(crate) fn multiple() -> Self {
        Self::plain(IconName::Files)
    }

    /// The base icon, before the corner badge.
    pub(crate) fn base(self) -> IconName {
        self.base
    }

    /// The corner badge, present only when the entry is a symbolic link.
    pub(crate) fn badge(self) -> Option<IconName> {
        self.badge
    }

    pub(crate) fn directory_icon(path: &Path) -> IconName {
        static DIRECTORIES: OnceLock<Option<UserDirs>> = OnceLock::new();
        let Some(dirs) = DIRECTORIES.get_or_init(UserDirs::new) else {
            return IconName::Folder;
        };
        Self::user_directory_icon(path, dirs)
    }

    /// Ordered FreeDesktop Icon Theme candidates for `entry` (MIME, XDG user dirs, `.desktop`).
    pub(crate) fn candidates_for_entry(entry: &Entry) -> IconCandidates {
        if let Some(info) = entry.desktop_entry()
            && info.trust.is_trusted()
        {
            let mut list = IconCandidates::empty();
            if let Some(DesktopEntryIconInfo::Name(name)) = info.icon.as_ref() {
                list.push(name.as_ref().to_owned());
            }
            return list;
        }
        match entry.kind {
            EntryKind::Directory => Self::directory_icon_candidates(&entry.path),
            EntryKind::File => Self::candidates_for_content(entry.details.content.as_ref()),
            EntryKind::SymbolicLink => Self::candidates_for_link(entry),
            EntryKind::Other => IconCandidates::from("application-octet-stream"),
            EntryKind::Unknown => IconCandidates::empty(),
        }
    }

    /// Ordered FreeDesktop Icon Theme candidates for a directory path (including XDG user dirs).
    pub(crate) fn directory_icon_candidates(path: &Path) -> IconCandidates {
        static DIRECTORIES: OnceLock<Option<UserDirs>> = OnceLock::new();
        let Some(dirs) = DIRECTORIES.get_or_init(UserDirs::new) else {
            return IconCandidates::from("folder");
        };
        Self::user_directory_icon_candidates(path, dirs)
    }

    fn user_directory_icon_candidates(path: &Path, dirs: &UserDirs) -> IconCandidates {
        if path == dirs.home_dir() {
            return IconCandidates::from(vec!["user-home", "folder-home", "folder"]);
        }
        let use_default_names = Self::uses_default_user_dir_names();
        let relative = path.strip_prefix(dirs.home_dir()).ok();
        let special: Option<&[&str]> = [
            (
                dirs.desktop_dir(),
                "Desktop",
                &["user-desktop", "folder-desktop", "folder"][..],
            ),
            (
                dirs.document_dir(),
                "Documents",
                &["folder-documents", "folder"][..],
            ),
            (
                dirs.download_dir(),
                "Downloads",
                &["folder-download", "folder-downloads", "folder"][..],
            ),
            (
                dirs.picture_dir(),
                "Pictures",
                &["folder-pictures", "folder-images", "folder"][..],
            ),
            (
                dirs.audio_dir(),
                "Music",
                &["folder-music", "folder-sound", "folder"][..],
            ),
            (dirs.video_dir(), "Videos", &["folder-videos", "folder"][..]),
            (
                dirs.public_dir(),
                "Public",
                &["folder-publicshare", "folder"][..],
            ),
            (
                dirs.template_dir(),
                "Templates",
                &["folder-templates", "folder"][..],
            ),
        ]
        .into_iter()
        .find_map(|(directory, default_name, icons)| {
            let matches = directory.map_or_else(
                || use_default_names && relative == Some(Path::new(default_name)),
                |directory| path == directory,
            );
            matches.then_some(icons)
        });
        match special {
            Some(icons) => IconCandidates::from(icons.to_vec()),
            None => IconCandidates::from("folder"),
        }
    }

    /// Ordered FreeDesktop Icon Theme candidates derived from a detected [`ContentType`].
    pub(crate) fn candidates_for_content(content: Option<&ContentType>) -> IconCandidates {
        let mut list = IconCandidates::empty();
        if let Some(content) = content {
            if let Some(mime) = content.mime.as_deref() {
                for name in mime_icon_candidates(mime) {
                    list.push(name);
                }
            }
            for fallback in Self::category_icon_candidates(Some(content.category)) {
                list.push(*fallback);
            }
        } else {
            for fallback in Self::category_icon_candidates(None) {
                list.push(*fallback);
            }
        }
        list
    }

    fn candidates_for_link(entry: &Entry) -> IconCandidates {
        let Some(target) = entry.details.target.as_ref() else {
            return IconCandidates::empty();
        };
        match target {
            LinkTarget::Broken | LinkTarget::Unreachable => IconCandidates::empty(),
            LinkTarget::Resolved { kind, content } => match kind {
                EntryKind::Directory => Self::directory_icon_candidates(&entry.path),
                EntryKind::File => Self::candidates_for_content(content.as_ref()),
                EntryKind::Other => IconCandidates::from("application-octet-stream"),
                EntryKind::Unknown | EntryKind::SymbolicLink => IconCandidates::empty(),
            },
        }
    }

    fn category_icon_candidates(category: Option<ContentCategory>) -> &'static [&'static str] {
        match category {
            Some(ContentCategory::Text) => &["text-x-generic"],
            Some(ContentCategory::Code) => &["text-x-script", "text-x-source", "text-x-generic"],
            Some(ContentCategory::Document) => &["x-office-document", "text-x-generic"],
            Some(ContentCategory::Image) => &["image-x-generic"],
            Some(ContentCategory::Audio) => &["audio-x-generic"],
            Some(ContentCategory::Video) => &["video-x-generic"],
            Some(ContentCategory::Archive) => &["package-x-generic", "application-x-archive"],
            Some(ContentCategory::DiskImage) => &["media-optical", "application-x-cd-image"],
            Some(ContentCategory::Executable) => &["application-x-executable"],
            Some(ContentCategory::Shortcut) => &["application-x-desktop", "emblem-symbolic-link"],
            Some(ContentCategory::Font) => &["font-x-generic"],
            Some(ContentCategory::Binary) | None => &["application-octet-stream"],
        }
    }

    fn uses_default_user_dir_names() -> bool {
        static USE_DEFAULT_NAMES: OnceLock<bool> = OnceLock::new();
        *USE_DEFAULT_NAMES.get_or_init(|| {
            BaseDirs::new().is_some_and(|base| {
                base.config_dir()
                    .join("user-dirs.dirs")
                    .try_exists()
                    .is_ok_and(|exists| !exists)
            })
        })
    }

    fn user_directory_icon(path: &Path, dirs: &UserDirs) -> IconName {
        if path == dirs.home_dir() {
            return IconName::House;
        }
        let use_default_names = Self::uses_default_user_dir_names();
        let relative = path.strip_prefix(dirs.home_dir()).ok();
        [
            (dirs.desktop_dir(), "Desktop", IconName::Monitor),
            (dirs.document_dir(), "Documents", IconName::FileText),
            (dirs.download_dir(), "Downloads", IconName::FolderDown),
            (dirs.picture_dir(), "Pictures", IconName::Images),
            (dirs.audio_dir(), "Music", IconName::Music),
            (dirs.video_dir(), "Videos", IconName::Video),
            (dirs.public_dir(), "Public", IconName::Users),
            (dirs.template_dir(), "Templates", IconName::LayoutTemplate),
        ]
        .into_iter()
        .find_map(|(directory, default_name, icon)| {
            let matches = directory.map_or_else(
                || use_default_names && relative == Some(Path::new(default_name)),
                |directory| path == directory,
            );
            matches.then_some(icon)
        })
        .unwrap_or(IconName::Folder)
    }

    fn for_content(content: Option<&ContentType>) -> Self {
        Self::plain(Self::category_icon(content.map(|content| content.category)))
    }

    fn for_link(entry: &Entry) -> Self {
        let Some(target) = entry.details.target.as_ref() else {
            return Self::plain(IconName::Link);
        };
        Self::for_link_target(&entry.path, target)
    }

    fn for_link_target(path: &Path, target: &LinkTarget) -> Self {
        match target {
            // A dangling link is the only state that shows the broken-chain icon.
            LinkTarget::Broken => Self::plain(IconName::Unlink),
            // The target exists as far as the path goes but could not be inspected;
            // that is not the same as a missing target, so keep the link badge.
            LinkTarget::Unreachable => Self::badged(IconName::FileQuestionMark, IconName::Link),
            LinkTarget::Resolved { kind, content } => {
                let base = match kind {
                    EntryKind::Directory => Self::directory_icon(path),
                    EntryKind::File => {
                        Self::category_icon(content.as_ref().map(|content| content.category))
                    }
                    EntryKind::Other => IconName::File,
                    EntryKind::Unknown => IconName::FileQuestionMark,
                    EntryKind::SymbolicLink => IconName::Link,
                };
                Self::badged(base, IconName::Link)
            }
        }
    }

    pub(crate) fn category_icon(category: Option<ContentCategory>) -> IconName {
        match category {
            Some(ContentCategory::Text) => IconName::FileText,
            Some(ContentCategory::Code) => IconName::FileCode,
            Some(ContentCategory::Document) => IconName::FileType,
            Some(ContentCategory::Image) => IconName::FileImage,
            Some(ContentCategory::Audio) => IconName::FileMusic,
            Some(ContentCategory::Video) => IconName::FileVideoCamera,
            Some(ContentCategory::Archive) => IconName::FileArchive,
            Some(ContentCategory::DiskImage) => IconName::Disc,
            Some(ContentCategory::Executable) => IconName::FileTerminal,
            Some(ContentCategory::Shortcut) => IconName::ExternalLink,
            Some(ContentCategory::Font) => IconName::Type,
            Some(ContentCategory::Binary) | None => IconName::File,
        }
    }

    pub(crate) fn plain(base: IconName) -> Self {
        Self { base, badge: None }
    }

    fn badged(base: IconName, badge: IconName) -> Self {
        Self {
            base,
            badge: Some(badge),
        }
    }
}
