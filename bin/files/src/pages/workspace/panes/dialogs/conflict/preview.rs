//! Directional source-to-destination comparison cards, context strip, and metadata badges.

use std::{path::Path, time::UNIX_EPOCH};

use gds::ui::time::{Format as TimeFormat, Presentation as TimePresentation, now as clock_now};
use gds::ui::{IconName, IconProps, TagProps, TagSize, TagTone};
use zgui::prelude::*;
use zgui::view;

use crate::{
    entities::file::ui::EntryPresentation,
    features::file_operations::{
        paste::{ConflictKind, EntryInfo, EntryKind, PasteConflict},
        transfer,
    },
    shared::i18n,
};

pub(super) fn build_context_strip(conflict: &PasteConflict) -> Option<AnyView> {
    let show_location = conflict.relative_dir.is_some();
    let remaining = conflict.remaining_after_current;
    if !show_location && remaining == 0 {
        return None;
    }
    let location_text = format_destination_location(
        &conflict.task.destination_dir,
        conflict.relative_dir.as_deref(),
    );
    let location_label = gds::t_untracked!("transfer-conflict-location", location = location_text);
    let remaining_view = (remaining > 0).then(|| {
        let label = gds::i18n::count_untracked("transfer-conflict-remaining", remaining);
        view! {
            text(class = "gds-files-conflict__context-remaining") { {label} }
        }
    });
    Some(AnyView::new(view! {
        row(class = "gds-files-conflict__context") {
            text(class = "gds-files-conflict__context-location") { {location_label} }
            {remaining_view}
        }
    }))
}

pub(super) fn render_comparison_section(mode: transfer::Mode, conflict: &PasteConflict) -> AnyView {
    let kind = conflict.kind;
    let (incoming_parent, existing_parent) =
        distinguishing_parent_labels(&conflict.source.path, &conflict.existing.path);
    let (incoming_badges, existing_badges) =
        comparison_badges(&conflict.source, &conflict.existing);
    let incoming_role_key = match mode {
        transfer::Mode::Copy => "transfer-conflict-incoming-copy",
        transfer::Mode::Move => "transfer-conflict-incoming-move",
    };
    let incoming_card = render_entry_card(
        i18n::text_untracked(incoming_role_key),
        &conflict.source,
        incoming_parent,
        true,
        CardAccent::None,
        incoming_badges,
    );
    let existing_accent = match kind {
        ConflictKind::FileIntoFile => CardAccent::AtRisk,
        ConflictKind::DirectoryIntoDirectory => CardAccent::MergeTarget,
        ConflictKind::TypeMismatch | ConflictKind::SameEntry => CardAccent::None,
    };
    let existing_card = render_entry_card(
        i18n::text_untracked("transfer-conflict-existing"),
        &conflict.existing,
        existing_parent,
        false,
        existing_accent,
        existing_badges,
    );
    let (connector_label, connector_tone) = match kind {
        ConflictKind::FileIntoFile => (
            i18n::text_untracked("transfer-conflict-arrow-replace"),
            Some("danger"),
        ),
        ConflictKind::DirectoryIntoDirectory => (
            i18n::text_untracked("transfer-conflict-arrow-merge"),
            Some("primary"),
        ),
        ConflictKind::TypeMismatch | ConflictKind::SameEntry => {
            (i18n::text_untracked("transfer-conflict-arrow-clash"), None)
        }
    };

    AnyView::new(view! {
        column(class = "gds-files-conflict__compare") {
            {incoming_card}
            row(
                class = "gds-files-conflict__connector",
                attr:data-tone = connector_tone.map(str::to_owned),
            ) {
                Icon(name = IconName::ArrowDown, size = 14.0)
                text { {connector_label} }
            }
            {existing_card}
        }
    })
}

fn format_destination_location(dest_dir: &Path, relative_dir: Option<&Path>) -> String {
    if let Some(rel) = relative_dir {
        let root_name = dest_dir
            .ancestors()
            .nth(rel.components().count())
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        let rel_display = rel.to_string_lossy();
        match root_name {
            Some(root) if !root.is_empty() => format!("{root}/{rel_display}"),
            _ => rel_display.into_owned(),
        }
    } else {
        compact_tail_path(dest_dir, 3)
    }
}

fn compact_tail_path(path: &Path, max_components: usize) -> String {
    let segments: Vec<String> = path
        .components()
        .filter_map(|comp| match comp {
            std::path::Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if segments.is_empty() {
        return path.to_string_lossy().into_owned();
    }
    if segments.len() <= max_components {
        segments.join("/")
    } else {
        let tail = &segments[segments.len() - max_components..];
        format!("…/{}", tail.join("/"))
    }
}

/// Returns compact parent-directory labels for `source` and `existing` that include enough
/// trailing components to show where the two paths actually diverge (avoiding two cards that both
/// just say `sub`).
fn distinguishing_parent_labels(
    source: &Path,
    existing: &Path,
) -> (Option<String>, Option<String>) {
    let Some(src_parent) = source.parent() else {
        return (None, existing.parent().map(|p| compact_tail_path(p, 2)));
    };
    let Some(dst_parent) = existing.parent() else {
        return (Some(compact_tail_path(src_parent, 2)), None);
    };
    let to_segments = |dir: &Path| -> Vec<String> {
        dir.components()
            .filter_map(|comp| match comp {
                std::path::Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect()
    };
    let src_segs = to_segments(src_parent);
    let dst_segs = to_segments(dst_parent);
    if src_segs.is_empty() || dst_segs.is_empty() {
        return (
            Some(src_parent.to_string_lossy().into_owned()),
            Some(dst_parent.to_string_lossy().into_owned()),
        );
    }
    // Count matching trailing components (e.g. `.../Project/sub` vs `.../Project/sub`) and take
    // one extra component so the diverging parent (`src` vs `dst`) is always visible.
    let matching_tail = src_segs
        .iter()
        .rev()
        .zip(dst_segs.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let keep = (matching_tail + 1).clamp(1, 4);
    (
        Some(compact_tail_path(src_parent, keep)),
        Some(compact_tail_path(dst_parent, keep)),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardAccent {
    None,
    AtRisk,
    MergeTarget,
}

struct Badge {
    label: String,
    muted: bool,
}

fn render_entry_card(
    role_label: String,
    info: &EntryInfo,
    parent_label: Option<String>,
    is_source: bool,
    accent: CardAccent,
    badges: Vec<Badge>,
) -> AnyView {
    let icon = match info.kind {
        EntryKind::Directory => IconName::Folder,
        EntryKind::SymbolicLink => IconName::Link,
        EntryKind::File | EntryKind::Other | EntryKind::Unknown => IconName::File,
    };
    let display_name = info.name.to_string_lossy().into_owned();
    let meta = format_entry_meta(info, parent_label, is_source);
    let badge_views = badges
        .into_iter()
        .map(|badge| {
            let tone = if badge.muted {
                TagTone::Default
            } else {
                TagTone::Primary
            };
            view! {
                Tag(
                    pill = true,
                    outline = true,
                    size = TagSize::Xs,
                    tone = tone,
                ) {
                    {badge.label}
                }
            }
            .into_view()
        })
        .collect::<Vec<_>>();
    AnyView::new(view! {
        row(
            class = "gds-files-conflict__card",
            attr:data-at-risk = (accent == CardAccent::AtRisk).then(|| "true".to_owned()),
            attr:data-merge-target = (accent == CardAccent::MergeTarget).then(|| "true".to_owned()),
        ) {
            Icon(
                name = icon,
                size = 18.0,
                class = "gds-files-conflict__card-icon",
            )
            column(class = "gds-files-conflict__card-body") {
                row(class = "gds-files-conflict__card-head") {
                    text(class = "gds-files-conflict__card-role") { {role_label} }
                    {badge_views}
                }
                text(class = "gds-files-conflict__card-name") { {display_name} }
                text(class = "gds-files-conflict__card-meta") { {meta} }
            }
        }
    })
}

fn format_entry_meta(info: &EntryInfo, parent_label: Option<String>, is_source: bool) -> String {
    let mut parts = Vec::with_capacity(4);
    if let Some(folder) = parent_label.filter(|f| !f.is_empty()) {
        let folder_part = if is_source {
            gds::t_untracked!("transfer-conflict-from-folder", folder = folder)
        } else {
            gds::t_untracked!("transfer-conflict-in-folder", folder = folder)
        };
        parts.push(folder_part);
    }
    match info.kind {
        EntryKind::Directory => {
            parts.push(i18n::text_untracked("kind-directory"));
            if let Some(items) = info.items {
                let key = if items.truncated {
                    "directory-item-count-at-least"
                } else {
                    "directory-item-count"
                };
                parts.push(gds::i18n::count_untracked(key, items.count as usize));
            }
        }
        EntryKind::File => {
            if let Some(size) = info.size {
                parts.push(EntryPresentation::format_size(size));
            }
        }
        EntryKind::SymbolicLink => {
            parts.push(i18n::text_untracked("kind-link"));
        }
        EntryKind::Other | EntryKind::Unknown => {
            parts.push(i18n::text_untracked("kind-other"));
        }
    }
    if let TimePresentation::Absolute { text } =
        TimeFormat::Absolute.presentation(info.modified, clock_now())
    {
        parts.push(text);
    }
    if parts.is_empty() {
        "—".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn comparison_badges(incoming: &EntryInfo, existing: &EntryInfo) -> (Vec<Badge>, Vec<Badge>) {
    let mut incoming_badges = Vec::new();
    let mut existing_badges = Vec::new();

    let same_second = match (incoming.modified, existing.modified) {
        (Some(a), Some(b)) => {
            let secs =
                |t: std::time::SystemTime| t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
            secs(a).is_some() && secs(a) == secs(b)
        }
        _ => false,
    };

    if incoming.kind == EntryKind::File
        && existing.kind == EntryKind::File
        && incoming.size.is_some()
        && incoming.size == existing.size
        && same_second
    {
        incoming_badges.push(Badge {
            label: i18n::text_untracked("transfer-conflict-badge-identical"),
            muted: true,
        });
        return (incoming_badges, existing_badges);
    }

    if let (Some(incoming_time), Some(existing_time)) = (incoming.modified, existing.modified)
        && !same_second
    {
        if incoming_time > existing_time {
            incoming_badges.push(Badge {
                label: i18n::text_untracked("transfer-conflict-badge-newer"),
                muted: false,
            });
        } else if existing_time > incoming_time {
            existing_badges.push(Badge {
                label: i18n::text_untracked("transfer-conflict-badge-newer"),
                muted: false,
            });
        }
    }
    if incoming.kind == EntryKind::File
        && existing.kind == EntryKind::File
        && let (Some(incoming_size), Some(existing_size)) = (incoming.size, existing.size)
    {
        if incoming_size > existing_size {
            incoming_badges.push(Badge {
                label: i18n::text_untracked("transfer-conflict-badge-larger"),
                muted: false,
            });
        } else if existing_size > incoming_size {
            existing_badges.push(Badge {
                label: i18n::text_untracked("transfer-conflict-badge-larger"),
                muted: false,
            });
        }
    }
    (incoming_badges, existing_badges)
}
