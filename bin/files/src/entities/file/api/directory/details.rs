//! Presentation metadata for a directory entry.
//!
//! Every value that the platform cannot provide stays `None`. Callers must show
//! such a value as unknown instead of inventing one; in particular an entry whose
//! metadata could not be read keeps its place in the listing with empty details.

use std::{borrow::Cow, fs, path::PathBuf, sync::Arc, time::SystemTime};

use gds::service::desktop::{DesktopEntryFile, DesktopEntryIcon, DesktopEntryKind, TrustStatus};

use super::{ChildCount, EntryKind, identity::IdentityCache, permissions::Permissions};

/// Supported FreeDesktop `.desktop` launcher kind for presentation and dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopLauncherKind {
    Application {
        /// Optional `Path=` working directory (`Type=Application`).
        working_dir: Option<PathBuf>,
        /// Whether `Terminal=true` (`Type=Application`).
        terminal: bool,
    },
    Link,
}

/// Resolved icon metadata for a `.desktop` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEntryIconInfo {
    /// Existing local absolute path from `Icon=/abs/path/...` per Desktop Entry Spec 1.5.
    Path {
        path: PathBuf,
        size: Option<u64>,
        modified: Option<SystemTime>,
    },
    /// Non-absolute Icon Theme name from `Icon=name` resolved via `gds::ui::ThemedIcon`.
    Name(Arc<str>),
}

/// Lightweight parsed summary of a `.desktop` file stored on [`EntryDetails`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntryInfo {
    pub kind: DesktopLauncherKind,
    /// Localized `Name` from `[Desktop Entry]`.
    pub localized_name: Arc<str>,
    /// Pre-lowercased `localized_name` when non-ASCII, mirroring `EntryData::search_name`.
    pub(super) search_name: Option<Box<str>>,
    pub comment: Option<Arc<str>>,
    /// Resolved `Icon=` path or Icon Theme name, when valid and present.
    pub icon: Option<DesktopEntryIconInfo>,
    /// Trust state evaluated per Dolphin / `KDesktopFile::isAuthorizedDesktopFile`.
    pub trust: TrustStatus,
    /// Human-readable `Exec=` or `URL=` preview for dialogs and Properties.
    pub target_preview: Arc<str>,
}

impl DesktopEntryInfo {
    pub(super) fn from_parsed(parsed: &DesktopEntryFile) -> Self {
        let kind = match parsed.kind() {
            DesktopEntryKind::Application(app) => DesktopLauncherKind::Application {
                working_dir: app.working_dir.clone(),
                terminal: app.terminal,
            },
            DesktopEntryKind::Link(_) => DesktopLauncherKind::Link,
        };
        let icon = match parsed.icon() {
            Some(DesktopEntryIcon::Path(path)) => match fs::metadata(path) {
                Ok(meta) if meta.is_file() => Some(DesktopEntryIconInfo::Path {
                    path: path.clone(),
                    size: Some(meta.len()),
                    modified: meta.modified().ok(),
                }),
                _ => None,
            },
            Some(DesktopEntryIcon::Name(name)) => {
                Some(DesktopEntryIconInfo::Name(Arc::from(name.as_str())))
            }
            None => None,
        };
        let name = parsed.name();
        let search_name = (!name.is_ascii()).then(|| name.to_lowercase().into_boxed_str());
        Self {
            kind,
            localized_name: Arc::from(name),
            search_name,
            comment: parsed.comment().map(Arc::from),
            icon,
            trust: parsed.trust(),
            target_preview: Arc::from(parsed.target_preview()),
        }
    }
}

/// Everything the table and details panel need beyond the entry name and size.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryDetails {
    /// Metadata revision, including xattr changes; distinct from file modification time.
    pub changed: Option<(i64, i64)>,
    /// Last access time, sampled before any content probe reads the entry.
    pub accessed: Option<SystemTime>,
    /// Birth time, only when the platform and filesystem report one. A change
    /// time must never stand in for it.
    pub created: Option<SystemTime>,
    pub owner: Option<Owner>,
    pub group: Option<Group>,
    pub permissions: Option<Permissions>,
    /// `true` when the current effective user cannot write the entry.
    pub read_only: Option<bool>,
    /// Broad category and concrete format of the entry content.
    pub content: Option<ContentType>,
    /// Symlink target classification; `None` for entries that are not symlinks.
    pub target: Option<LinkTarget>,
    /// Direct child count, only for a directory that could be read. `None` for
    /// other entries and for unreadable directories, which must show as unknown.
    pub children: Option<ChildCount>,
    /// Parsed FreeDesktop `.desktop` launcher metadata, populated lazily during
    /// background enrichment or single-item inspection.
    pub desktop_entry: Option<DesktopEntryInfo>,
}

impl EntryDetails {
    /// Sample the metadata of one entry. The result never fails: unavailable
    /// fields stay `None` so a listing is not lost over missing metadata.
    pub(super) fn from_metadata(metadata: &fs::Metadata, identities: &mut IdentityCache) -> Self {
        let mut details = Self {
            accessed: metadata.accessed().ok(),
            created: metadata.created().ok(),
            ..Self::default()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            details.changed = Some((metadata.ctime(), metadata.ctime_nsec()));

            let uid = metadata.uid();
            let gid = metadata.gid();
            let permissions = Permissions::from_mode(metadata.mode());
            details.owner = Some(Owner {
                uid,
                name: identities.user_name(uid),
                is_current_user: identities.is_current_user(uid),
            });
            details.group = Some(Group {
                gid,
                name: identities.group_name(gid),
            });
            details.read_only = Some(!identities.can_write(uid, gid, permissions.mode));
            details.permissions = Some(permissions);
        }
        #[cfg(not(unix))]
        {
            let _ = identities;
        }
        details
    }

    /// Content shown for the entry itself, or for a symlink target when the link
    /// itself has no content of its own.
    pub fn display_content(&self) -> Option<&ContentType> {
        self.content
            .as_ref()
            .or_else(|| match self.target.as_ref()? {
                LinkTarget::Resolved { content, .. } => content.as_ref(),
                LinkTarget::Broken | LinkTarget::Unreachable => None,
            })
    }
}

/// Owner of an entry, identified by numeric id and, when resolvable, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub uid: u32,
    /// Login name; `None` when the id has no database entry or lookup failed.
    pub name: Option<Arc<str>>,
    /// Compared against the effective user id of the process, not `$USER`.
    pub is_current_user: bool,
}

impl Owner {
    /// Name for display; the numeric id is the documented fallback.
    pub fn label(&self) -> Cow<'_, str> {
        match &self.name {
            Some(name) => Cow::Borrowed(name),
            None => Cow::Owned(self.uid.to_string()),
        }
    }
}

/// Owning group of an entry, identified by numeric id and, when resolvable, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub gid: u32,
    /// Group name; `None` when the id has no database entry or lookup failed.
    pub name: Option<Arc<str>>,
}

impl Group {
    /// Name for display; the numeric id is the documented fallback.
    pub fn label(&self) -> Cow<'_, str> {
        match &self.name {
            Some(name) => Cow::Borrowed(name),
            None => Cow::Owned(self.gid.to_string()),
        }
    }
}

/// Broad kind of content shown in the type column.
///
/// The declaration order is the order used when sorting by type, so variants are
/// grouped from text to binary rather than alphabetically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentCategory {
    Text,
    Code,
    Document,
    Image,
    Audio,
    Video,
    Archive,
    DiskImage,
    Executable,
    Shortcut,
    Font,
    /// Recognised as non-text content, but no narrower category applies.
    Binary,
}

/// How a [`ContentType`] classification was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionSource {
    /// Explicit FreeDesktop `user.mime_type` extended attribute override.
    Xattr,
    /// Matched from filename rules (`mime.cache` / `globs2`).
    Filename,
    /// Matched from generated GitHub Linguist source-code rules.
    Linguist,
    /// Matched from file header magic signatures.
    Magic,
    /// Inferred from the text-vs-binary byte heuristic (`text/plain` or `application/octet-stream`).
    Heuristic,
}

/// Broad category plus MIME/language identity for one piece of content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentType {
    pub category: ContentCategory,
    /// Unambiguous source language name from Linguist C0 fallback (e.g. `Zig`, `Nix`, `Dockerfile`).
    pub code_language: Option<Arc<str>>,
    /// Canonical MIME type when recognized or inferred.
    pub mime: Option<Arc<str>>,
    /// Origin of this classification (used to retain unknown extensions on heuristic fallbacks).
    pub source: DetectionSource,
    /// Whether this content can be previewed as plain text (excludes binary Documents like `.ots`/`.pdf`).
    pub text_previewable: bool,
}

impl ContentType {
    pub(super) fn from_mime(
        category: ContentCategory,
        mime: Arc<str>,
        source: DetectionSource,
        text_previewable: bool,
    ) -> Self {
        Self {
            category,
            code_language: None,
            mime: Some(mime),
            source,
            text_previewable,
        }
    }

    pub(super) fn from_linguist(language: &'static str) -> Self {
        Self {
            category: ContentCategory::Code,
            code_language: Some(Arc::from(language)),
            mime: None,
            source: DetectionSource::Linguist,
            text_previewable: true,
        }
    }

    pub(super) fn from_linguist_data(language: &'static str) -> Self {
        Self {
            category: ContentCategory::Text,
            code_language: Some(Arc::from(language)),
            mime: None,
            source: DetectionSource::Linguist,
            text_previewable: true,
        }
    }
}

/// Result of inspecting a symlink without replacing the link with its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// The target exists; `kind` and `content` describe it.
    Resolved {
        kind: EntryKind,
        /// Content of a resolved regular-file target.
        content: Option<ContentType>,
    },
    /// The target does not exist.
    Broken,
    /// The target could not be inspected, for example a permission error or a loop.
    Unreachable,
}
