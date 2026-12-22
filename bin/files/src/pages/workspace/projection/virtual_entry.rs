//! Shared presentation, filtering, and sorting for virtual entries (remote and archive views).

use std::{cmp::Ordering, ffi::OsStr, time::SystemTime};

use gds::i18n;
use gds::ui::{IconCandidates, IconName};

use crate::entities::file::{
    directory::{self, MimeGeneration, content_type_from_filename},
    sorting,
    ui::{EntryPresentation, FileIcon},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum VirtualEntryKind {
    Directory,
    File,
    SymbolicLink,
    Other,
}

impl From<gds::service::remote::EntryKind> for VirtualEntryKind {
    fn from(kind: gds::service::remote::EntryKind) -> Self {
        match kind {
            gds::service::remote::EntryKind::Directory => Self::Directory,
            gds::service::remote::EntryKind::File => Self::File,
            gds::service::remote::EntryKind::SymbolicLink => Self::SymbolicLink,
            gds::service::remote::EntryKind::Other => Self::Other,
        }
    }
}

impl From<gds::service::archive::EntryKind> for VirtualEntryKind {
    fn from(kind: gds::service::archive::EntryKind) -> Self {
        match kind {
            gds::service::archive::EntryKind::Directory => Self::Directory,
            gds::service::archive::EntryKind::File => Self::File,
            gds::service::archive::EntryKind::SymbolicLink => Self::SymbolicLink,
            gds::service::archive::EntryKind::Other => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) struct VirtualEntryView<'a> {
    pub name: &'a str,
    pub kind: VirtualEntryKind,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

pub(in crate::pages::workspace) trait AsVirtualEntry {
    fn as_virtual_entry(&self) -> VirtualEntryView<'_>;
}

impl AsVirtualEntry for gds::service::remote::Entry {
    fn as_virtual_entry(&self) -> VirtualEntryView<'_> {
        VirtualEntryView {
            name: &self.name,
            kind: VirtualEntryKind::from(self.kind),
            size: self.size,
            modified: self.modified,
        }
    }
}

impl AsVirtualEntry for super::super::state::model::ArchiveRow {
    fn as_virtual_entry(&self) -> VirtualEntryView<'_> {
        VirtualEntryView {
            name: &self.meta.name,
            kind: VirtualEntryKind::from(self.meta.kind),
            size: self.meta.size,
            modified: self.meta.modified,
        }
    }
}

pub(in crate::pages::workspace) fn matches_virtual_filter(
    entry: VirtualEntryView<'_>,
    filter_lower: &str,
    show_hidden: bool,
) -> bool {
    (show_hidden || !entry.name.starts_with('.'))
        && (filter_lower.is_empty() || entry.name.to_lowercase().contains(filter_lower))
}

fn virtual_type_sort_rank(
    generation: &MimeGeneration,
    entry: VirtualEntryView<'_>,
) -> (u8, Option<directory::ContentCategory>) {
    match entry.kind {
        VirtualEntryKind::Directory => (0, None),
        VirtualEntryKind::File => (
            1,
            generation
                .detect_from_name(OsStr::new(entry.name))
                .map(|ct| ct.category),
        ),
        VirtualEntryKind::SymbolicLink => (2, None),
        VirtualEntryKind::Other => (3, None),
    }
}

pub(in crate::pages::workspace) fn sort_virtual_entries<T>(
    generation: &MimeGeneration,
    entries: &mut [T],
    sort: sorting::Sort,
    view: impl Fn(&T) -> VirtualEntryView<'_>,
) {
    entries.sort_by(|left, right| {
        let left = view(left);
        let right = view(right);
        let dirs_first = (right.kind == VirtualEntryKind::Directory)
            .cmp(&(left.kind == VirtualEntryKind::Directory));
        if dirs_first != Ordering::Equal {
            return dirs_first;
        }
        let primary = match sort.key {
            sorting::Key::Size => left.size.cmp(&right.size),
            sorting::Key::Modified | sorting::Key::Accessed => left.modified.cmp(&right.modified),
            sorting::Key::Type | sorting::Key::DetailedType => {
                virtual_type_sort_rank(generation, left)
                    .cmp(&virtual_type_sort_rank(generation, right))
            }
            _ => Ordering::Equal,
        };
        let ordered = match sort.direction {
            sorting::Direction::Ascending => primary,
            sorting::Direction::Descending => primary.reverse(),
        };
        let tie = left.name.cmp(right.name);
        if ordered == Ordering::Equal {
            match sort.direction {
                sorting::Direction::Ascending => tie,
                sorting::Direction::Descending => tie.reverse(),
            }
        } else {
            ordered.then(tie)
        }
    });
}

pub(in crate::pages::workspace) fn virtual_entry_artwork(
    entry: VirtualEntryView<'_>,
) -> (IconName, Option<IconName>, bool) {
    match entry.kind {
        VirtualEntryKind::Directory => (IconName::Folder, None, true),
        VirtualEntryKind::File => {
            let category = content_type_from_filename(OsStr::new(entry.name)).map(|ct| ct.category);
            (FileIcon::category_icon(category), None, false)
        }
        VirtualEntryKind::SymbolicLink => {
            if let Some(ct) = content_type_from_filename(OsStr::new(entry.name)) {
                (
                    FileIcon::category_icon(Some(ct.category)),
                    Some(IconName::Link),
                    false,
                )
            } else {
                (IconName::Link, None, false)
            }
        }
        VirtualEntryKind::Other => (IconName::FileQuestionMark, None, false),
    }
}

pub(in crate::pages::workspace) fn virtual_entry_type_label(entry: VirtualEntryView<'_>) -> String {
    match entry.kind {
        VirtualEntryKind::Directory => i18n::text("kind-directory"),
        VirtualEntryKind::File => content_type_from_filename(OsStr::new(entry.name)).map_or_else(
            || i18n::text("kind-file"),
            |ct| EntryPresentation::content_type_label(&ct),
        ),
        VirtualEntryKind::SymbolicLink => i18n::text("kind-link"),
        VirtualEntryKind::Other => i18n::text("kind-other"),
    }
}

pub(in crate::pages::workspace) fn virtual_entry_icon_candidates(
    entry: VirtualEntryView<'_>,
) -> IconCandidates {
    match entry.kind {
        VirtualEntryKind::Directory => IconCandidates::from("folder"),
        VirtualEntryKind::File => FileIcon::candidates_for_content(
            content_type_from_filename(OsStr::new(entry.name)).as_ref(),
        ),
        VirtualEntryKind::SymbolicLink => content_type_from_filename(OsStr::new(entry.name))
            .map_or_else(IconCandidates::empty, |content| {
                FileIcon::candidates_for_content(Some(&content))
            }),
        VirtualEntryKind::Other => IconCandidates::empty(),
    }
}

#[cfg(test)]
mod tests;
