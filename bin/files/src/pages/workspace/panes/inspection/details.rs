//! Workspace details sidebar pane, standalone properties window, and shared details layout.

#[cfg(unix)]
use std::collections::HashSet;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gds::app::Gds;
use gds::service::file_inspection::{
    ExternalThumbnailers, FileFacts, Metadata, Request, Source as InspectionSource,
};
use gds::service::file_tags;
use gds::service::task_manager::{Owner as TaskOwner, Scope};
use gds::ui::button::{ButtonProps, ButtonVariant};
use gds::ui::capacity::CapacityBarProps;
use gds::ui::feedback::tooltip::HintTooltipProps;
use gds::ui::file_inspection::{Cache, Options, State as InspectionState};
use gds::ui::frame::FrameProps;
use gds::ui::thumbnail::{ThumbnailProps, ViewFn};
use gds::ui::time::Timestamp;
use gds::ui::window::{TitleBarProps, workspace_options};
use gds::ui::{IconName, IconProps, Shortcut, ThemedIconProps};
use gds::{i18n, t};
use tokio_util::sync::CancellationToken;
use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthStr as _;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RenderEffect, RwSignal, on_cleanup_local, spawn_local};
use zgui::runtime::{WindowHandle, try_use_windows};
use zgui::view::{Either, EventCx, current_host, events, install_stylesheet};
use zgui::vocab::{Key, Modifiers, NamedKey};
use zgui::{css, view};
use zgui_ui::SpinnerProps;

use crate::entities::file::{
    directory::{self, Entry, EntryKind},
    ui::{EntryPresentation, FileIcon, UNKNOWN_VALUE},
};
use crate::entities::location::{Location, volumes};
use crate::entities::preferences;

use super::Inspection;
use super::artwork::{
    badge_pill_view, file_artwork_view, install_artwork_stylesheet, row_icon_candidates,
};
use super::info;
use crate::pages::workspace::{
    projection::Geometry,
    state::{context::Context, model::Row},
};

const DETAILS_SHEET: &str = "gds-files-workspace-details";

const DETAILS_CSS: &str = css!(
    r#"
    .gds-files-details {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
        overflow: hidden;
        box-sizing: border-box;
        background: transparent;
        border-left: 1px solid var(--gds-border);
    }

    .gds-files-details__scroll {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
        overflow-y: auto;
        overflow-x: hidden;
    }

    .gds-files-details__empty {
        flex: 1 1 0%;
        align-items: center;
        justify-content: center;
        gap: 10px;
        padding: 20px;
        background: transparent;
        border-left: 1px solid var(--gds-border);
    }

    .gds-files-details__empty-icon {
        width: 28px;
        height: 28px;
        color: var(--gds-muted-foreground);
    }

    .gds-files-details__empty-text {
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-muted-foreground);
        text-align: center;
    }

    .gds-files-details__content {
        display: flex;
        flex-direction: column;
        flex: 0 0 auto;
        width: 100%;
        min-width: 0;
    }

    .gds-files-details__hero {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0;
        flex-shrink: 0;
        align-items: center;
        gap: 10px;
        padding: 14px 14px 12px 14px;
        box-sizing: border-box;
        border-bottom: 1px solid var(--gds-border);
    }

    .gds-files-details__body {
        display: flex;
        flex-direction: column;
        flex: 0 0 auto;
        width: 100%;
        min-width: 0;
        padding: 12px 14px 14px 14px;
        gap: 12px;
        box-sizing: border-box;
    }

    .gds-files-details__fallback-slot {
        width: 64px;
        height: 64px;
        flex-shrink: 0;
    }

    .gds-files-details__thumb-wrap {
        position: relative;
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        height: 168px;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background: var(--gds-surface-container-low, var(--gds-surface));
        box-sizing: border-box;
        overflow: hidden;
        flex-shrink: 0;
        color: var(--gds-muted-foreground);
    }

    .gds-files-details__thumb.gds-thumbnail {
        width: 100%;
        height: 100%;
    }

    .gds-files-details__thumb-wrap > .gds-files-artwork-badge {
        right: 6px;
        bottom: 6px;
    }

    .gds-files-details__title-slot {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        min-width: 0;
        height: calc(44px * var(--gds-font-scale, 1));
        flex-shrink: 0;
        overflow: hidden;
    }

    .gds-files-details__title-trigger.zui-tooltip__trigger {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        max-width: 100%;
        min-width: 0;
        max-height: 100%;
        overflow: hidden;
    }

    .gds-files-details__title {
        display: block;
        width: 100%;
        min-width: 0;
        max-height: calc(44px * var(--gds-font-scale, 1));
        font-size: var(--gds-text-md, 16px);
        line-height: calc(22px * var(--gds-font-scale, 1));
        font-weight: 600;
        color: var(--gds-foreground);
        text-align: center;
        white-space: normal;
        overflow-wrap: anywhere;
        overflow: hidden;
    }

    .gds-files-details__rows {
        gap: 8px;
    }

    .gds-files-details__row {
        display: flex;
        flex-direction: row;
        align-items: baseline;
        justify-content: space-between;
        gap: 12px;
    }

    .gds-files-details__label {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        flex-shrink: 0;
    }

    .gds-files-details__value {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-foreground);
        text-align: right;
        min-width: 0;
        overflow-wrap: anywhere;
    }

    .gds-files-details__tags-section {
        gap: 8px;
        padding-top: 10px;
        border-top: 1px solid var(--gds-border);
    }

    .gds-files-details__comment-text {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-foreground);
        text-align: left;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
    }

    .gds-files-details__tags-list {
        display: flex;
        flex-direction: row;
        flex-wrap: wrap;
        gap: 6px;
    }

    .gds-files-details__tag-chip {
        padding: 2px 8px;
        border-radius: 999px;
        font-size: var(--gds-text-xs, 12px);
        background: var(--gds-surface);
        border: 1px solid var(--gds-border);
        color: var(--gds-foreground);
    }

    .gds-files-properties-root {
        display: flex;
        flex-direction: column;
        width: 100%;
        height: 100%;
        min-width: 0;
        min-height: 0;
    }

    .gds-files-properties-root:focus {
        outline: none;
    }

    .gds-files-properties-window {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
        overflow: hidden;
        background-color: var(--gds-content-bg, var(--gds-content));
    }
    "#
);

fn install_details_stylesheet() {
    install_artwork_stylesheet();
    if current_host().is_some() {
        install_stylesheet(DETAILS_SHEET, DETAILS_CSS);
    }
}

fn metadata_row(label_key: &'static str, value: AnyView) -> AnyView {
    AnyView::new(view! {
        row(class = "gds-files-details__row") {
            text(class = "gds-files-details__label") {{i18n::text(label_key)}}
            box(class = "gds-files-details__value") {
                {value}
            }
        }
    })
}

fn text_row(label_key: &'static str, value: String) -> AnyView {
    metadata_row(
        label_key,
        AnyView::new(view! {
            text(class = "gds-files-details__value") {{value}}
        }),
    )
}

/// Format a title for the fixed 2-line details slot (`max_cols` display width units across two
/// lines), preserving the trailing extension/suffix via middle ellipsis when clamping 3+ line
/// names and reporting whether a hover tooltip should expose the full unabbreviated title.
pub(super) fn format_two_line_title(name: &str, max_cols: usize) -> (String, bool) {
    let total = name.width();
    if total <= max_cols {
        return (name.to_owned(), total > max_cols.saturating_sub(4));
    }
    let budget = max_cols.saturating_sub(1);
    let tail_budget = (budget / 3).clamp(8, 16);
    let mut tail_parts: Vec<&str> = Vec::new();
    let mut tail_cols = 0usize;
    for grapheme in name.graphemes(true).rev() {
        let w = grapheme.width();
        if tail_cols + w > tail_budget {
            break;
        }
        tail_cols += w;
        tail_parts.push(grapheme);
    }
    tail_parts.reverse();

    let head_budget = budget.saturating_sub(tail_cols);
    let mut out = String::with_capacity(name.len());
    let mut head_cols = 0usize;
    for grapheme in name.graphemes(true) {
        let w = grapheme.width();
        if head_cols + w > head_budget {
            break;
        }
        head_cols += w;
        out.push_str(grapheme);
    }
    out.push('…');
    for part in tail_parts {
        out.push_str(part);
    }
    (out, true)
}

fn details_stage_media_view(
    cache: Cache,
    thumb_src: InspectionSource,
    icon: FileIcon,
    candidates: gds::ui::IconCandidates,
    is_directory: bool,
) -> AnyView {
    let badge_overlay = icon
        .badge()
        .map(|badge_icon| badge_pill_view(badge_icon, 36.0));
    let thumb_wrap_ref = NodeRef::new();
    #[cfg(test)]
    super::artwork::tests::record_details_thumb_node(thumb_wrap_ref);
    AnyView::new(view! {
        box(node_ref = thumb_wrap_ref, class = "gds-files-details__thumb-wrap") {
            {Either::<_, ()>::Left(view! {
                Thumbnail(
                    cache = cache,
                    source = thumb_src,
                    fallback = ViewFn::new(move || {
                        file_artwork_view(icon, candidates.clone(), 64.0, is_directory)
                    }),
                    show_status = true,
                    class = "gds-files-details__thumb",
                ) {}
                {badge_overlay}
            })}
        }
    })
}

fn details_stage_icon_view(
    icon: FileIcon,
    candidates: gds::ui::IconCandidates,
    is_directory: bool,
) -> AnyView {
    let thumb_wrap_ref = NodeRef::new();
    let fallback_ref = NodeRef::new();
    #[cfg(test)]
    {
        super::artwork::tests::record_details_thumb_node(thumb_wrap_ref);
        super::artwork::tests::record_details_fallback_node(fallback_ref);
    }
    let badge_overlay = icon
        .badge()
        .map(|badge_icon| badge_pill_view(badge_icon, 64.0));
    AnyView::new(view! {
        box(node_ref = thumb_wrap_ref, class = "gds-files-details__thumb-wrap") {
            {Either::<(), _>::Right(view! {
                box(
                    node_ref = fallback_ref,
                    class = "gds-files-artwork-slot gds-files-details__fallback-slot",
                    attr:data-directory = move || is_directory.then(|| "true".to_owned()),
                ) {
                    ThemedIcon(
                        candidates = candidates,
                        fallback = icon.base(),
                        size = 64.0,
                        icon_style = gds::appearance::icon_theme::IconStyle::Color,
                    ) {}
                    {badge_overlay}
                }
            })}
        }
    })
}

fn details_hero_view(stage: AnyView, full_title: &str, panel_chrome: bool) -> AnyView {
    let max_cols = if panel_chrome { 48 } else { 72 };
    let (display_title, show_tooltip) = format_two_line_title(full_title, max_cols);
    let title_slot_ref = NodeRef::new();
    #[cfg(test)]
    super::artwork::tests::record_details_title_slot_node(title_slot_ref);
    let inner = if show_tooltip {
        let tip = full_title.to_owned();
        Either::Left(
            view! {
                HintTooltip(text = tip, trigger_class = "gds-files-details__title-trigger") {
                    text(class = "gds-files-details__title") {{display_title}}
                }
            }
            .into_view(),
        )
    } else {
        Either::Right(
            view! {
                text(class = "gds-files-details__title") {{display_title}}
            }
            .into_view(),
        )
    };
    AnyView::new(view! {
        column(class = "gds-files-details__hero") {
            {stage}
            box(node_ref = title_slot_ref, class = "gds-files-details__title-slot") {
                {inner}
            }
        }
    })
}

fn details_content_view(hero: AnyView, body: AnyView) -> AnyView {
    let body_ref = NodeRef::new();
    #[cfg(test)]
    super::artwork::tests::record_details_body_node(body_ref);
    AnyView::new(view! {
        column(class = "gds-files-details__scroll") {
            column(class = "gds-files-details__content") {
                {hero}
                column(node_ref = body_ref, class = "gds-files-details__body") {
                    {body}
                }
            }
        }
    })
}

const MULTI_DIR_ENTRY_LIMIT: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirectoryMeasurement {
    Exact(u64),
    Partial {
        bytes: u64,
        capped: bool,
        skipped_errors: usize,
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MultiDirSizeState {
    Loading,
    Measured(DirectoryMeasurement),
}

struct MultiDirSizeJob {
    dirs: Vec<PathBuf>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl MultiDirSizeJob {
    fn new() -> Self {
        Self {
            dirs: Vec::new(),
            generation: 0,
            cancel: None,
        }
    }

    fn cancel_active(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.generation = self.generation.wrapping_add(1);
        self.dirs.clear();
    }
}

fn measure_local_directories(
    dirs: &[PathBuf],
    cancel: &AtomicBool,
) -> Option<DirectoryMeasurement> {
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut succeeded_entries = 0usize;
    let mut skipped_errors = 0usize;
    #[cfg(unix)]
    let mut seen_hardlinks: HashSet<(u64, u64)> = HashSet::new();

    for root in dirs {
        for entry in walkdir::WalkDir::new(root).follow_links(false) {
            if visited.is_multiple_of(64) && cancel.load(Ordering::Relaxed) {
                return None;
            }
            visited += 1;
            if visited > MULTI_DIR_ENTRY_LIMIT {
                return Some(DirectoryMeasurement::Partial {
                    bytes: total,
                    capped: true,
                    skipped_errors,
                });
            }
            let Ok(entry) = entry else {
                skipped_errors = skipped_errors.saturating_add(1);
                continue;
            };
            if !entry.file_type().is_file() {
                succeeded_entries = succeeded_entries.saturating_add(1);
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                skipped_errors = skipped_errors.saturating_add(1);
                continue;
            };
            succeeded_entries = succeeded_entries.saturating_add(1);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                if meta.nlink() > 1 && !seen_hardlinks.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
            total = total.saturating_add(meta.len());
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if skipped_errors > 0 && succeeded_entries == 0 {
        Some(DirectoryMeasurement::Unavailable)
    } else if skipped_errors > 0 {
        Some(DirectoryMeasurement::Partial {
            bytes: total,
            capped: false,
            skipped_errors,
        })
    } else {
        Some(DirectoryMeasurement::Exact(total))
    }
}

fn format_multi_dir_size(
    state: MultiDirSizeState,
    file_bytes: u64,
    has_unsized_non_local: bool,
) -> String {
    match state {
        MultiDirSizeState::Loading => i18n::text("details-calculating"),
        MultiDirSizeState::Measured(DirectoryMeasurement::Exact(bytes)) => {
            let sum = file_bytes.saturating_add(bytes);
            let formatted = EntryPresentation::format_size(sum);
            if has_unsized_non_local {
                format!("≥ {formatted}")
            } else {
                formatted
            }
        }
        MultiDirSizeState::Measured(DirectoryMeasurement::Partial { bytes, .. }) => {
            let sum = file_bytes.saturating_add(bytes);
            format!("≥ {}", EntryPresentation::format_size(sum))
        }
        MultiDirSizeState::Measured(DirectoryMeasurement::Unavailable) => {
            if file_bytes > 0 {
                format!("≥ {}", EntryPresentation::format_size(file_bytes))
            } else {
                UNKNOWN_VALUE.to_owned()
            }
        }
    }
}

fn empty_details_state(icon: IconName, text: String) -> AnyView {
    AnyView::new(view! {
        column(class = "gds-files-details__empty") {
            Icon(name = icon, class = "gds-files-details__empty-icon")
            text(class = "gds-files-details__empty-text") {{text}}
        }
    })
}

fn static_row_details(ctx: &Context, row: &Row) -> AnyView {
    let candidates = row_icon_candidates(ctx, row);
    match row {
        Row::Place(location) => {
            let hero = details_hero_view(
                details_stage_icon_view(
                    FileIcon::plain(location.icon()),
                    candidates,
                    matches!(location, Location::Directory(_)),
                ),
                &location.label(),
                true,
            );
            let body = AnyView::new(view! {
                column(class = "gds-files-details__rows") {
                    {text_row("place-location", location.display_address())}
                }
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::Trash(entry) => {
            let size = entry
                .size
                .map(EntryPresentation::format_size)
                .or_else(|| entry.items.map(|n| i18n::count("item-count", n)))
                .unwrap_or_else(|| UNKNOWN_VALUE.to_owned());
            let is_dir = entry.kind == EntryKind::Directory;
            let title = row.label();
            let hero = details_hero_view(
                details_stage_icon_view(FileIcon::plain(row.icon()), candidates, is_dir),
                &title,
                true,
            );
            let body = AnyView::new(view! {
                column(class = "gds-files-details__rows") {
                    {text_row("recycle-original-location", entry.original_path.display().to_string())}
                    {metadata_row("recycle-deleted-at", AnyView::new(view! { {Timestamp::new(entry.deleted_at)} }))}
                    {text_row("size", size)}
                }
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::Tag(tag) => {
            let title = row.label();
            let hero = details_hero_view(
                details_stage_icon_view(FileIcon::plain(IconName::Tag), candidates, false),
                &title,
                true,
            );
            let body = AnyView::new(view! {
                column(class = "gds-files-details__rows") {
                    {text_row("tags-title", tag.clone())}
                }
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::Remote(entry) => {
            let size = entry
                .size
                .map(EntryPresentation::format_size)
                .unwrap_or_else(|| UNKNOWN_VALUE.to_owned());
            let is_dir = entry.kind == gds::service::remote::EntryKind::Directory;
            let hero = details_hero_view(
                details_stage_icon_view(FileIcon::plain(row.icon()), candidates, is_dir),
                &entry.name,
                true,
            );
            let body = AnyView::new(view! {
                column(class = "gds-files-details__rows") {
                    {text_row("place-location", entry.address.uri().to_owned())}
                    {metadata_row("modified", AnyView::new(view! { {Timestamp::new(entry.modified)} }))}
                    {text_row("size", size)}
                }
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::Volume(volume) => {
            let state = ctx.0.volumes.capacity(&volume.id);
            let (cap_label, fraction, unavailable) = match state {
                Some(volumes::CapacityState::Ready(cap)) => (
                    t!(
                        "device-capacity",
                        available = EntryPresentation::format_size(cap.available),
                        total = EntryPresentation::format_size(cap.total)
                    ),
                    Some(cap.unavailable_fraction()),
                    false,
                ),
                Some(volumes::CapacityState::Unavailable(reason)) => (reason, None, true),
                None | Some(volumes::CapacityState::Loading) => {
                    if volume.mount_points.is_empty() {
                        (i18n::text("device-not-mounted"), None, true)
                    } else {
                        (i18n::text("device-capacity-loading"), None, false)
                    }
                }
            };
            let fs = if volume.filesystem.is_empty() {
                UNKNOWN_VALUE.to_owned()
            } else {
                volume.filesystem.clone()
            };
            let mounts = if volume.mount_points.is_empty() {
                i18n::text("device-not-mounted")
            } else {
                volume
                    .mount_points
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let snapshot = ctx.0.volumes.snapshot_untracked();
            let vol_icon = crate::entities::location::volume_icon(volume, &snapshot);
            let hero = details_hero_view(
                details_stage_icon_view(FileIcon::plain(vol_icon), candidates, false),
                &volume.name,
                true,
            );
            let body = AnyView::new(view! {
                column(class = "gds-files-details__rows") {
                    {text_row("volume-format", fs)}
                    {text_row("volume-default-mount", mounts)}
                }
                CapacityBar(label = cap_label, fraction = fraction, unavailable = unavailable)
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::File(_) => AnyView::new(()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ChangedStamp {
    seconds: i64,
    nanos: i64,
}

impl From<(i64, i64)> for ChangedStamp {
    fn from((seconds, nanos): (i64, i64)) -> Self {
        Self { seconds, nanos }
    }
}

struct CachedDetailsEntry {
    path: PathBuf,
    changed: Option<ChangedStamp>,
    tags_enabled: bool,
    details_revision: u64,
    properties: Properties,
}

impl CachedDetailsEntry {
    fn matches(
        &self,
        path: &Path,
        changed: Option<ChangedStamp>,
        tags_enabled: bool,
        details_revision: u64,
    ) -> bool {
        self.path == path
            && self.changed == changed
            && self.tags_enabled == tags_enabled
            && self.details_revision == details_revision
    }
}

fn replace_cached_details(
    slot: &RefCell<Option<CachedDetailsEntry>>,
    next: Option<CachedDetailsEntry>,
) {
    // Explicitly dispose the outgoing selection's child `Owner` outside any `Arena` lock so
    // unmounting the departed view never triggers a re-entrant `Arena::with_mut` deadlock.
    let previous = std::mem::replace(&mut *slot.borrow_mut(), next);
    if let Some(entry) = previous {
        entry.properties.dispose();
    }
}

#[derive(Default)]
struct MultiSelectionSummary {
    count: usize,
    file_bytes: u64,
    folders: usize,
    files: usize,
    links: usize,
    local_dirs: Vec<PathBuf>,
    has_unsized_non_local: bool,
}

impl MultiSelectionSummary {
    fn record(&mut self, item: &Row) {
        self.count += 1;
        match item {
            Row::File(e) => match e.kind {
                EntryKind::Directory => {
                    self.folders += 1;
                    self.local_dirs.push(e.path.clone());
                }
                EntryKind::SymbolicLink => {
                    self.links += 1;
                }
                EntryKind::File | EntryKind::Other => {
                    self.files += 1;
                    if let Some(bytes) = e.size {
                        self.file_bytes = self.file_bytes.saturating_add(bytes);
                    } else {
                        self.has_unsized_non_local = true;
                    }
                }
                EntryKind::Unknown => {
                    self.has_unsized_non_local = true;
                }
            },
            Row::Trash(e) => match e.kind {
                EntryKind::Directory => {
                    self.folders += 1;
                    self.has_unsized_non_local = true;
                }
                EntryKind::SymbolicLink => {
                    self.links += 1;
                }
                EntryKind::File | EntryKind::Other => {
                    self.files += 1;
                    if let Some(bytes) = e.size {
                        self.file_bytes = self.file_bytes.saturating_add(bytes);
                    } else {
                        self.has_unsized_non_local = true;
                    }
                }
                EntryKind::Unknown => {
                    self.has_unsized_non_local = true;
                }
            },
            Row::Remote(e) => match e.kind {
                gds::service::remote::EntryKind::Directory => {
                    self.folders += 1;
                    self.has_unsized_non_local = true;
                }
                gds::service::remote::EntryKind::SymbolicLink => {
                    self.links += 1;
                }
                gds::service::remote::EntryKind::File | gds::service::remote::EntryKind::Other => {
                    self.files += 1;
                    if let Some(bytes) = e.size {
                        self.file_bytes = self.file_bytes.saturating_add(bytes);
                    } else {
                        self.has_unsized_non_local = true;
                    }
                }
            },
            Row::Place(Location::Directory(path)) => {
                self.folders += 1;
                self.local_dirs.push(PathBuf::from(path));
            }
            Row::Place(_) | Row::Tag(_) | Row::Volume(_) => {
                self.has_unsized_non_local = true;
            }
        }
    }
}

enum DetailsSelection {
    Hidden,
    Empty,
    Single(Box<Row>),
    Multiple(MultiSelectionSummary),
}

fn summarize_details_selection(
    tab: &crate::pages::workspace::state::model::Tab,
) -> DetailsSelection {
    if tab.is_pure_tag_catalogue() {
        return DetailsSelection::Hidden;
    }
    let mut first: Option<Row> = None;
    let mut multi: Option<MultiSelectionSummary> = None;
    tab.visit_selected(|row| {
        if let Some(summary) = multi.as_mut() {
            summary.record(row);
        } else if let Some(prev) = first.take() {
            let mut summary = MultiSelectionSummary::default();
            summary.record(&prev);
            summary.record(row);
            multi = Some(summary);
        } else {
            first = Some(row.clone());
        }
    });
    if let Some(summary) = multi {
        DetailsSelection::Multiple(summary)
    } else if let Some(only) = first {
        DetailsSelection::Single(Box::new(only))
    } else {
        DetailsSelection::Empty
    }
}

impl Inspection<'_> {
    pub(in crate::pages::workspace) fn toggle_details(&self) {
        let ctx = self.0;
        if !Geometry(ctx).details_permitted_untracked() {
            return;
        }
        ctx.0.details.update(|visible| *visible = !*visible);
        let visible = ctx.0.details.get_untracked();
        let location = ctx.0.state.borrow().tab().navigation.location().clone();
        ctx.update(|state| {
            state.places.set_details(location, visible);
        });
        ctx.save_places();
    }

    pub(in crate::pages::workspace) fn details_view(&self) -> AnyView {
        install_details_stylesheet();
        let ctx = self.0.clone();
        let cached_entry: Rc<RefCell<Option<CachedDetailsEntry>>> = Rc::new(RefCell::new(None));
        let details_rev = self.0.0.details_revision;
        let multi_dir_job = Rc::new(RefCell::new(MultiDirSizeJob::new()));
        let multi_dir_sig = self.0.0.owner.with(|| {
            let job_cleanup = Rc::clone(&multi_dir_job);
            let cache_cleanup = Rc::clone(&cached_entry);
            on_cleanup_local(move || {
                job_cleanup.borrow_mut().cancel_active();
                replace_cached_details(&cache_cleanup, None);
            });
            RwSignal::new_local(MultiDirSizeState::Loading)
        });

        AnyView::new(move || {
            let selection = ctx.read(|state| summarize_details_selection(state.tab()));

            let row = match selection {
                DetailsSelection::Hidden => {
                    multi_dir_job.borrow_mut().cancel_active();
                    replace_cached_details(&cached_entry, None);
                    return AnyView::new(());
                }
                DetailsSelection::Empty => {
                    multi_dir_job.borrow_mut().cancel_active();
                    replace_cached_details(&cached_entry, None);
                    return empty_details_state(IconName::Info, i18n::text("preview-empty"));
                }
                DetailsSelection::Multiple(MultiSelectionSummary {
                    count,
                    file_bytes,
                    folders,
                    files,
                    links,
                    local_dirs,
                    has_unsized_non_local,
                }) => {
                    replace_cached_details(&cached_entry, None);

                    let size_row = if !local_dirs.is_empty() {
                        let needs_spawn = multi_dir_job.borrow().dirs != local_dirs;
                        if needs_spawn {
                            let cancel = Arc::new(AtomicBool::new(false));
                            let my_gen = {
                                let mut job = multi_dir_job.borrow_mut();
                                if let Some(prev) = job.cancel.take() {
                                    prev.store(true, Ordering::Relaxed);
                                }
                                job.generation = job.generation.wrapping_add(1);
                                job.dirs.clone_from(&local_dirs);
                                job.cancel = Some(Arc::clone(&cancel));
                                job.generation
                            };
                            let _ = multi_dir_sig.try_set(MultiDirSizeState::Loading);
                            let dirs_for_task = local_dirs;
                            let cancel_for_task = Arc::clone(&cancel);
                            let job_ref = Rc::clone(&multi_dir_job);
                            let sig = multi_dir_sig;
                            let task = ctx.scope().spawn_blocking_named(
                                "Calculate selected directory sizes",
                                move || measure_local_directories(&dirs_for_task, &cancel_for_task),
                            );
                            ctx.0.owner.with(|| {
                                drop(spawn_local(async move {
                                    let outcome = task.await;
                                    if job_ref.borrow().generation != my_gen {
                                        return;
                                    }
                                    let next_state = match outcome {
                                        Ok(Some(measurement)) => {
                                            MultiDirSizeState::Measured(measurement)
                                        }
                                        Ok(None) | Err(_) => MultiDirSizeState::Measured(
                                            DirectoryMeasurement::Unavailable,
                                        ),
                                    };
                                    let _ = sig.try_set(next_state);
                                }));
                            });
                        }
                        metadata_row(
                            "size",
                            AnyView::new(view! {
                                text(class = "gds-files-details__value") {
                                    {move || {
                                        let state = multi_dir_sig.try_get().unwrap_or(
                                            MultiDirSizeState::Measured(
                                                DirectoryMeasurement::Unavailable,
                                            ),
                                        );
                                        format_multi_dir_size(
                                            state,
                                            file_bytes,
                                            has_unsized_non_local,
                                        )
                                    }}
                                }
                            }),
                        )
                    } else {
                        multi_dir_job.borrow_mut().cancel_active();
                        let size_label = if files > 0 && !has_unsized_non_local {
                            EntryPresentation::format_size(file_bytes)
                        } else if file_bytes > 0 {
                            format!("≥ {}", EntryPresentation::format_size(file_bytes))
                        } else if files == 0 && links > 0 && !has_unsized_non_local {
                            EntryPresentation::format_size(0)
                        } else {
                            UNKNOWN_VALUE.to_owned()
                        };
                        text_row("size", size_label)
                    };

                    let mut rows = vec![text_row("details-items", count.to_string()), size_row];
                    if folders > 0 {
                        rows.push(text_row("details-folders", folders.to_string()));
                    }
                    if files > 0 {
                        rows.push(text_row("details-files", files.to_string()));
                    }
                    if links > 0 {
                        rows.push(text_row("details-links", links.to_string()));
                    }

                    let summary_title = t!("preview-multiple", count);
                    let hero = details_hero_view(
                        details_stage_icon_view(
                            FileIcon::multiple(),
                            gds::ui::IconCandidates::empty(),
                            false,
                        ),
                        &summary_title,
                        true,
                    );
                    let body = AnyView::new(view! {
                        column(class = "gds-files-details__rows") {
                            {rows}
                        }
                    });
                    return AnyView::new(view! {
                        column(class = "gds-files-details") {
                            {details_content_view(hero, body)}
                        }
                    });
                }
                DetailsSelection::Single(row) => row,
            };

            multi_dir_job.borrow_mut().cancel_active();

            let row = row.as_ref();
            let tags_enabled = ctx.tags_enabled();
            let rev = details_rev.get();
            let local_entry_or_place: Option<Entry> = match row {
                Row::File(entry) => Some(entry.clone()),
                Row::Place(Location::Directory(path)) => {
                    let path_buf = PathBuf::from(path);
                    let props = {
                        let cache_hit = cached_entry
                            .borrow()
                            .as_ref()
                            .filter(|cached| cached.matches(&path_buf, None, tags_enabled, rev))
                            .map(|cached| cached.properties.clone());
                        if let Some(hit) = cache_hit {
                            hit
                        } else {
                            // Allocate per-selection signals in a dedicated child `Owner` parented
                            // to `ctx.0.owner` so cached `Properties` survive view re-runs while
                            // reclaiming arena slots immediately when the selection changes.
                            let cache = ctx.0.inspections.get_untracked();
                            let scope = ctx.scope();
                            let child_owner = ctx.0.owner.child();
                            let created = Properties::new_with_cache(
                                child_owner,
                                path_buf.clone(),
                                cache,
                                scope,
                                tags_enabled,
                                false,
                            );
                            replace_cached_details(
                                &cached_entry,
                                Some(CachedDetailsEntry {
                                    path: path_buf,
                                    changed: None,
                                    tags_enabled,
                                    details_revision: rev,
                                    properties: created.clone(),
                                }),
                            );
                            created
                        }
                    };
                    return props.view(true);
                }
                _ => None,
            };

            if let Some(entry) = local_entry_or_place {
                let changed = entry.details.changed.map(ChangedStamp::from);
                let props = {
                    let cache_hit = cached_entry
                        .borrow()
                        .as_ref()
                        .filter(|cached| cached.matches(&entry.path, changed, tags_enabled, rev))
                        .map(|cached| cached.properties.clone());
                    if let Some(hit) = cache_hit {
                        hit
                    } else {
                        let cache = ctx.0.inspections.get_untracked();
                        let scope = ctx.scope();
                        let child_owner = ctx.0.owner.child();
                        let created = Properties::from_entry(
                            child_owner,
                            entry.clone(),
                            cache,
                            scope,
                            tags_enabled,
                        );
                        replace_cached_details(
                            &cached_entry,
                            Some(CachedDetailsEntry {
                                path: entry.path.clone(),
                                changed,
                                tags_enabled,
                                details_revision: rev,
                                properties: created.clone(),
                            }),
                        );
                        created
                    }
                };
                return props.view(true);
            }

            replace_cached_details(&cached_entry, None);
            static_row_details(&ctx, row)
        })
    }
}

/// The application host shares this path index across desktop commands and browser windows.
#[derive(Clone, Default)]
pub(crate) struct PropertiesWindows(Rc<RefCell<HashMap<PathBuf, Weak<PropertyWindow>>>>);

struct PropertyWindow {
    path: PathBuf,
    windows: Weak<RefCell<HashMap<PathBuf, Weak<PropertyWindow>>>>,
    handle: OnceCell<WindowHandle>,
    pending_activation: RefCell<Option<String>>,
}

impl Drop for PropertyWindow {
    fn drop(&mut self) {
        if let Some(windows) = self.windows.upgrade() {
            let mut entries = windows.borrow_mut();
            if entries
                .get(&self.path)
                .is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self))
            {
                entries.remove(&self.path);
            }
        }
    }
}

impl PropertiesWindows {
    pub(crate) fn open(&self, paths: Vec<PathBuf>, startup_id: &str) {
        let mut token = (!startup_id.is_empty()).then_some(startup_id);
        let mut seen = std::collections::HashSet::new();
        for path in paths {
            if seen.insert(path.clone()) {
                self.open_one(path, token.take());
            }
        }
    }

    fn open_one(&self, path: PathBuf, token: Option<&str>) {
        let existing = self.0.borrow().get(&path).and_then(Weak::upgrade);
        if let Some(entry) = existing {
            if let Some(handle) = entry.handle.get().filter(|handle| handle.is_open()) {
                if let Some(token) = token {
                    gds::ui::window::activate_with_token(handle, token);
                }
                handle.focus();
            } else if let Some(token) = token {
                entry.pending_activation.replace(Some(token.to_owned()));
            }
            return;
        }
        let Some(windows) = try_use_windows() else {
            return;
        };
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| path.display().to_string());
        let registration = Rc::new(PropertyWindow {
            path: path.clone(),
            windows: Rc::downgrade(&self.0),
            handle: OnceCell::new(),
            pending_activation: RefCell::default(),
        });
        self.0
            .borrow_mut()
            .insert(path, Rc::downgrade(&registration));
        let mut pending = Some(registration.clone());
        let mut options = workspace_options(title.clone(), None)
            .with_size(420.0, 640.0)
            .with_min_size(360.0, 420.0);
        if let Some(token) = token {
            options = options.with_activation_token(token.to_owned());
        }

        let handle = windows.open(options, move || {
            let registration = pending.take().expect("one mount per properties window");
            if let Some(token) = registration.pending_activation.take() {
                gds::ui::window::activate_with_token(&use_window(), &token);
            }
            let gds = Gds::current();
            let _ = gds.appearance().install_window_sheet();
            let scope = gds.tasks().owner_scope("Properties window");
            install_details_stylesheet();
            let props = Properties::new(registration.path.clone(), scope);
            on_cleanup_local(move || drop(registration));
            let title_text = title.clone();
            let root_ref = NodeRef::new();
            let close_win = try_use_window();
            let ctrl_w = Shortcut::new(Key::character("w"), Modifiers::CONTROL);

            if let Some(clock) = zgui::view::Timers::current() {
                let focus_root = root_ref;
                drop(clock.request_frame(move |_| {
                    if focus_root.is_bound() {
                        focus_root.focus();
                    }
                }));
            }

            let props_body = props.view(false);
            view! {
                box(
                    node_ref = root_ref,
                    class = "gds-files-properties-root",
                    tabindex = Focus::Sequential,
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if ev.repeat {
                            return;
                        }
                        let is_esc = ev.key == Key::Named(NamedKey::Escape) && ev.modifiers.is_empty();
                        let is_ctrl_w = ctrl_w.matches(&ev.key, ev.modifiers)
                            || ctrl_w.matches(&ev.key_without_modifiers, ev.modifiers);
                        if (is_esc || is_ctrl_w)
                            && let Some(ref win) = close_win
                        {
                            win.close();
                            ev.prevent_default();
                            ev.stop_propagation();
                        }
                    },
                ) {
                    Frame(without_sidebar = true) {
                        TitleBar(title = title_text) {}
                        {props_body}
                    }
                }
            }
        });

        registration
            .handle
            .set(handle)
            .expect("one handle per properties window");
    }
}

#[derive(Clone)]
enum EntryState {
    Loading,
    Ready(Entry),
    Failed(String),
}

struct PropertiesInner {
    owner: Owner,
    owns_cache: bool,
    path: PathBuf,
    scope: Scope,
    cache: Cache,
    cache_revision: RwSignal<u64, LocalStorage>,
    entry: RwSignal<EntryState, LocalStorage>,
    tags: RwSignal<Option<Result<Vec<String>, String>>, LocalStorage>,
    extended_metadata: RwSignal<file_tags::ExtendedMetadata, LocalStorage>,
    comment: RwSignal<Option<Result<Option<String>, String>>, LocalStorage>,
    description_version: RwSignal<u64, LocalStorage>,
    tags_enabled: bool,
}

impl PropertiesInner {
    fn reconfigure_cache(&self, options: Options) {
        self.cache.reconfigure(options);
        let _ = self
            .cache_revision
            .try_update(|rev| *rev = rev.wrapping_add(1));
    }
}

impl Drop for PropertiesInner {
    fn drop(&mut self) {
        if self.owns_cache {
            self.cache.retire();
        }
        self.owner.cleanup();
    }
}

#[derive(Clone)]
pub(crate) struct Properties(Rc<PropertiesInner>);

impl Properties {
    fn dispose(&self) {
        if self.0.owns_cache {
            self.0.cache.retire();
        }
        self.0.owner.cleanup();
    }

    pub(crate) fn new(path: PathBuf, scope: Scope) -> Self {
        let quota = Gds::current().thumbnail_quota();
        Self::new_with_thumbnailer_loader(path, scope, move |use_bwrap, bwrap, cancel| {
            let quota = quota.clone();
            async move {
                ExternalThumbnailers::load(quota, use_bwrap, bwrap.as_deref(), &cancel)
                    .await
                    .ok()
            }
        })
    }

    fn new_with_thumbnailer_loader<F, Fut>(path: PathBuf, scope: Scope, loader: F) -> Self
    where
        F: Fn(bool, Option<PathBuf>, CancellationToken) -> Fut + 'static,
        Fut: std::future::Future<Output = Option<ExternalThumbnailers>> + Send + 'static,
    {
        let preferences = preferences::Service::current();
        let initial_prefs = preferences.snapshot();
        let owner = Owner::current().map_or_else(Owner::new, |parent| parent.child());
        let cache = owner
            .with(|| Cache::with_scope(scope.clone(), initial_prefs.files.preview.cache_options()));
        let props =
            Self::new_with_cache(owner, path, cache, scope, initial_prefs.tags.enabled, true);
        props.bind_thumbnailer_preferences(preferences, initial_prefs, Rc::new(loader));
        props
    }

    fn new_with_cache(
        owner: Owner,
        path: PathBuf,
        cache: Cache,
        scope: Scope,
        tags_enabled: bool,
        owns_cache: bool,
    ) -> Self {
        let inner = owner.with(|| {
            Rc::new(PropertiesInner {
                owner: owner.clone(),
                owns_cache,
                path,
                scope,
                cache,
                cache_revision: RwSignal::new_local(0),
                entry: RwSignal::new_local(EntryState::Loading),
                tags: RwSignal::new_local(None),
                extended_metadata: RwSignal::new_local(file_tags::ExtendedMetadata::default()),
                comment: RwSignal::new_local(None),
                description_version: RwSignal::new_local(0),
                tags_enabled,
            })
        });
        let props = Self(inner);
        props.observe_mime_reload();
        props.reload();
        props
    }

    fn bind_thumbnailer_preferences<F, Fut>(
        &self,
        preferences: preferences::Service,
        initial_prefs: preferences::Preferences,
        loader: Rc<F>,
    ) where
        F: Fn(bool, Option<PathBuf>, CancellationToken) -> Fut + 'static,
        Fut: std::future::Future<Output = Option<ExternalThumbnailers>> + Send + 'static,
    {
        let owner = self.0.owner.clone();
        let external_thumbnailers: Rc<RefCell<Option<Arc<ExternalThumbnailers>>>> =
            Rc::new(RefCell::new(None));
        let in_flight: Rc<RefCell<Option<TaskOwner>>> = Rc::new(RefCell::new(None));
        let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));

        let in_flight_cleanup = Rc::clone(&in_flight);
        let cache_cleanup = self.0.cache.clone();
        owner.with(|| {
            on_cleanup_local(move || {
                drop(in_flight_cleanup.borrow_mut().take());
                cache_cleanup.retire();
            });
        });

        let sync_external = {
            let weak = Rc::downgrade(&self.0);
            let preferences = preferences.clone();
            let external_thumbnailers = Rc::clone(&external_thumbnailers);
            let in_flight = Rc::clone(&in_flight);
            let generation = Rc::clone(&generation);
            let owner = owner.clone();
            let loader = Rc::clone(&loader);
            move |prefs: &preferences::Preferences| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let probe_gen = generation.get().wrapping_add(1);
                generation.set(probe_gen);
                drop(in_flight.borrow_mut().take());

                if !prefs.thumbnailers.enabled {
                    let had_runner = external_thumbnailers.borrow_mut().take().is_some();
                    if had_runner {
                        inner.reconfigure_cache(prefs.files.preview.cache_options_with(None));
                    }
                    return;
                }

                let probe_owner = inner.scope.named_child("Load external thumbnailers");
                let cancel = probe_owner.token();
                let use_bwrap = prefs.thumbnailers.use_bwrap;
                let bwrap = prefs.thumbnailers.commands.bwrap.clone();
                let future = loader(use_bwrap, bwrap, cancel);
                let task =
                    probe_owner.spawn_cancellable_named("Load external thumbnailers", future);
                *in_flight.borrow_mut() = Some(probe_owner);

                let weak = Weak::clone(&weak);
                let preferences = preferences.clone();
                let external_thumbnailers = Rc::clone(&external_thumbnailers);
                let in_flight = Rc::clone(&in_flight);
                let generation = Rc::clone(&generation);
                owner.with(move || {
                    drop(spawn_local(async move {
                        let result = task.await;
                        let Some(inner) = weak.upgrade() else {
                            return;
                        };
                        if generation.get() != probe_gen {
                            return;
                        }
                        drop(in_flight.borrow_mut().take());
                        let live_prefs = preferences.snapshot();
                        if !live_prefs.thumbnailers.enabled {
                            return;
                        }
                        let next = result.ok().flatten().map(Arc::new);
                        let changed = *external_thumbnailers.borrow() != next;
                        *external_thumbnailers.borrow_mut() = next.clone();
                        if changed {
                            inner.reconfigure_cache(
                                live_prefs.files.preview.cache_options_with(next),
                            );
                        }
                    }));
                });
            }
        };

        if initial_prefs.thumbnailers.enabled {
            sync_external(&initial_prefs);
        }

        let previous = RefCell::new(initial_prefs);
        let weak = Rc::downgrade(&self.0);
        let pref_state = preferences.state();
        owner.with(|| {
            let pref_fx = RenderEffect::new(move |_| {
                let current = pref_state.get();
                let prior = previous.replace(current.clone());
                if prior.thumbnailers != current.thumbnailers {
                    sync_external(&current);
                } else if prior.files.preview != current.files.preview
                    && let Some(inner) = weak.upgrade()
                {
                    let external = external_thumbnailers.borrow().clone();
                    inner.reconfigure_cache(current.files.preview.cache_options_with(external));
                }
            });
            on_cleanup_local(move || drop(pref_fx));
        });
    }

    fn from_entry(
        owner: Owner,
        entry: Entry,
        cache: Cache,
        scope: Scope,
        tags_enabled: bool,
    ) -> Self {
        let path = entry.path.clone();
        let is_file = entry.kind == EntryKind::File;
        let is_symlink = entry.kind == EntryKind::SymbolicLink;
        let generation = entry.mime_generation.clone();
        let missing_mime = entry
            .details
            .display_content()
            .and_then(|content| content.mime.as_ref())
            .filter(|mime| !generation.descriptions().is_cached(mime))
            .cloned();
        let inner = owner.with(|| {
            Rc::new(PropertiesInner {
                owner: owner.clone(),
                owns_cache: false,
                path,
                scope,
                cache,
                cache_revision: RwSignal::new_local(0),
                entry: RwSignal::new_local(EntryState::Ready(entry)),
                tags: RwSignal::new_local(None),
                extended_metadata: RwSignal::new_local(file_tags::ExtendedMetadata::default()),
                comment: RwSignal::new_local(None),
                description_version: RwSignal::new_local(0),
                tags_enabled,
            })
        });
        let props = Self(inner);
        props.observe_mime_reload();
        if let Some(mime) = missing_mime {
            props.load_description(generation, mime);
        }
        if is_file {
            props.load_extended_metadata();
        }
        if cfg!(target_os = "linux") && !is_symlink {
            props.load_comment();
        }
        if tags_enabled {
            props.load_tags();
        }
        props
    }

    fn observe_mime_reload(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0.owner.with(|| {
            directory::MimeCatalog::observe_reload(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.cache.invalidate(&inner.path);
                    Self(inner).reload();
                }
            })
        });
    }

    fn reload(&self) {
        let _ = self.0.entry.try_set(EntryState::Loading);
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let catalog = directory::MimeCatalog::current();
        let generation = catalog.snapshot();
        let preferred_locale = Gds::try_current().map(|gds| gds.i18n().language().locale());
        let requested = generation.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Inspect item properties", move || {
                Entry::inspect_with_locale(&generation, &path, preferred_locale)
                    .map_err(|err| err.to_string())
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(std::convert::identity);
                if !requested.same(&catalog.snapshot()) {
                    return;
                }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target = Self(inner);
                match result {
                    Ok(entry) => {
                        let is_file = entry.kind == EntryKind::File;
                        let is_symlink = entry.kind == EntryKind::SymbolicLink;
                        let _ = target.0.entry.try_set(EntryState::Ready(entry));
                        if is_file {
                            target.load_extended_metadata();
                        }
                        if cfg!(target_os = "linux") && !is_symlink {
                            target.load_comment();
                        }
                        if target.0.tags_enabled {
                            target.load_tags();
                        }
                    }
                    Err(message) => {
                        let _ = target.0.entry.try_set(EntryState::Failed(message));
                    }
                }
            }));
        });
    }

    fn load_extended_metadata(&self) {
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Read file extended metadata", move || {
                file_tags::read_extended_metadata(&path)
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(metadata) = task.await else {
                    return;
                };
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner.extended_metadata.try_set(metadata);
            }));
        });
    }

    fn load_comment(&self) {
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Read file comment", move || {
                file_tags::read_comment(&path).map_err(|err| err.to_string())
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(std::convert::identity);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner.comment.try_set(Some(result));
            }));
        });
    }

    fn load_tags(&self) {
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Read properties tags", move || {
                file_tags::read(&path).map_err(|err| err.to_string())
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(std::convert::identity);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner.tags.try_set(Some(result));
            }));
        });
    }

    fn load_description(&self, generation: directory::MimeGeneration, mime: Arc<str>) {
        let weak = Rc::downgrade(&self.0);
        let task = self
            .0
            .scope
            .spawn_blocking_named("Load MIME description", move || {
                generation.descriptions().preload_one(&mime)
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(true) = task.await else {
                    return;
                };
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner
                    .description_version
                    .try_update(|version| *version = version.wrapping_add(1));
            }));
        });
    }

    fn format_label(entry: &Entry) -> Option<String> {
        let detailed = EntryPresentation::detailed_type(entry);
        (!detailed.is_empty() && detailed != UNKNOWN_VALUE).then_some(detailed)
    }

    fn base_rows(&self, entry: &Entry) -> Vec<AnyView> {
        let mut rows = Vec::new();
        if let Some(info) = entry.desktop_entry() {
            if info.trust.is_trusted() && info.localized_name.as_ref() != entry.display_name {
                rows.push(text_row("details-file-name", entry.display_name.clone()));
            }
            if let Some(comment) = info.comment.as_deref() {
                rows.push(text_row("details-description", comment.to_owned()));
            }
            let (target_label, working_dir) = match &info.kind {
                directory::DesktopLauncherKind::Application { working_dir, .. } => {
                    ("details-command", working_dir.as_deref())
                }
                directory::DesktopLauncherKind::Link => ("details-target-url", None),
            };
            if !info.target_preview.is_empty() {
                rows.push(text_row(target_label, info.target_preview.to_string()));
            }
            if let Some(dir) = working_dir {
                rows.push(text_row("details-working-dir", dir.display().to_string()));
            }
            rows.push(text_row(
                "details-desktop-trust",
                i18n::text(if info.trust.is_trusted() {
                    "details-desktop-trusted"
                } else {
                    "details-desktop-untrusted"
                }),
            ));
        }
        rows.push(text_row("type", EntryPresentation::type_label(entry)));
        if let Some(format) = Self::format_label(entry) {
            rows.push(text_row("details-format", format));
        }
        if let Some(mime) = EntryPresentation::mime_type(entry) {
            rows.push(text_row("details-mime", mime.to_owned()));
        }
        rows.push(text_row("size", EntryPresentation::size_label(entry)));
        rows.push(metadata_row(
            "modified",
            AnyView::new(view! { {Timestamp::new(entry.modified)} }),
        ));
        if entry.details.accessed.is_some() {
            rows.push(metadata_row(
                "accessed",
                AnyView::new(view! { {Timestamp::new(entry.details.accessed)} }),
            ));
        }
        if entry.details.created.is_some() {
            rows.push(metadata_row(
                "details-created",
                AnyView::new(view! { {Timestamp::new(entry.details.created)} }),
            ));
        }
        let owner = EntryPresentation::owner(entry);
        rows.push(text_row("owner", owner.text));
        rows.push(text_row("group", EntryPresentation::group(entry)));
        if let Some(perms) = entry.details.permissions.as_ref() {
            rows.push(text_row("permissions", info::permissions(perms)));
        }
        let extended = self.0.extended_metadata.try_get().unwrap_or_default();
        if let Some(origin) = extended.origin_url {
            rows.push(text_row("details-origin", origin));
        }
        if let Some(referrer) = extended.referrer_url {
            rows.push(text_row("details-referrer", referrer));
        }
        if let Some(from) = extended.email_from {
            rows.push(text_row("details-email-from", from));
        }
        if let Some(subject) = extended.email_subject {
            rows.push(text_row("details-email-subject", subject));
        }
        if let Some(message_id) = extended.email_message_id {
            rows.push(text_row("details-email-message-id", message_id));
        }
        if let Some(charset) = extended.charset {
            rows.push(text_row("details-charset", charset));
        }
        rows
    }

    fn fact_rows(metadata: &Metadata) -> Vec<AnyView> {
        let mut rows = Vec::new();
        match metadata {
            Metadata::File(FileFacts::Image(image)) => {
                if let Some(size) = image.size {
                    rows.push(text_row("details-dimensions", info::dimensions(size)));
                    if let Some(aspect) = info::aspect_ratio(size) {
                        rows.push(text_row("details-aspect", aspect));
                    }
                }
                if let Some(depth) = image.bit_depth {
                    rows.push(text_row("details-bit-depth", depth.to_string()));
                }
                if let Some(alpha) = image.alpha {
                    rows.push(text_row(
                        "details-alpha",
                        i18n::text(if alpha { "details-yes" } else { "details-no" }),
                    ));
                }
            }
            Metadata::File(FileFacts::Audio(audio)) => {
                if let Some(duration) = audio.duration {
                    rows.push(text_row("details-duration", info::duration(duration)));
                }
                if let Some(rate) = audio.sample_rate {
                    rows.push(text_row("details-sample-rate", info::sample_rate(rate)));
                }
                if let Some(channels) = audio.channels {
                    rows.push(text_row("details-channels", channels.to_string()));
                }
                if let Some(depth) = audio.bit_depth {
                    rows.push(text_row("details-bit-depth", depth.to_string()));
                }
                if let Some(bitrate) = audio.bitrate {
                    rows.push(text_row("details-bitrate", info::bitrate(bitrate)));
                }
                if let Some(title) = audio.tags.title.as_ref() {
                    rows.push(text_row("details-title", title.clone()));
                }
                if let Some(artist) = audio.tags.artist.as_ref() {
                    rows.push(text_row("details-artist", artist.clone()));
                }
                if let Some(album) = audio.tags.album.as_ref() {
                    rows.push(text_row("details-album", album.clone()));
                }
                if let Some(genre) = audio.tags.genre.as_ref() {
                    rows.push(text_row("details-genre", genre.clone()));
                }
                if let Some(year) = audio.tags.year {
                    rows.push(text_row("details-year", year.to_string()));
                }
                if let Some(track) = audio.tags.track {
                    rows.push(text_row("details-track", track.to_string()));
                }
            }
            Metadata::File(FileFacts::Video(video)) => {
                if let Some(duration) = video.duration {
                    rows.push(text_row("details-duration", info::duration(duration)));
                }
                if let Some(dims) = video.dimensions {
                    rows.push(text_row("details-dimensions", info::dimensions(dims)));
                    if let Some(aspect) = info::aspect_ratio(dims) {
                        rows.push(text_row("details-aspect", aspect));
                    }
                }
                if let Some(codec) = video.codec.as_ref() {
                    rows.push(text_row("details-codec", codec.clone()));
                }
            }
            Metadata::File(FileFacts::Text(text)) => {
                rows.push(text_row(
                    "details-encoding",
                    text.encoding.label().to_owned(),
                ));
                if let Some(endings) = text.line_endings {
                    let label = match info::line_endings(endings) {
                        info::LineEndingLabel::Literal(value) => value.to_owned(),
                        info::LineEndingLabel::Message(key) => i18n::text(key),
                    };
                    rows.push(text_row("details-line-endings", label));
                }
            }
            Metadata::File(FileFacts::Unknown) => {}
            Metadata::Directory(dir) => {
                rows.push(text_row(
                    "details-folders",
                    info::count(dir.folders, dir.capped),
                ));
                rows.push(text_row(
                    "details-files",
                    info::count(dir.files, dir.capped),
                ));
                rows.push(text_row(
                    "details-links",
                    info::count(dir.links, dir.capped),
                ));
            }
            Metadata::Symlink(link) => {
                rows.push(text_row(
                    "details-target",
                    link.target.display().to_string(),
                ));
            }
        }
        rows
    }

    fn comment_section(&self, entry_kind: EntryKind) -> Option<AnyView> {
        if !cfg!(target_os = "linux") || entry_kind == EntryKind::SymbolicLink {
            return None;
        }
        let comment_sig = self.0.comment;
        Some(AnyView::new(move || {
            match comment_sig.try_get().flatten() {
                Some(Ok(Some(comment))) => AnyView::new(view! {
                    column(class = "gds-files-details__tags-section") {
                        text(class = "gds-files-details__label") {{i18n::text("details-comment")}}
                        text(class = "gds-files-details__comment-text") {{comment}}
                    }
                }),
                _ => AnyView::new(()),
            }
        }))
    }

    fn tags_section(&self, entry_kind: EntryKind) -> Option<AnyView> {
        if !self.0.tags_enabled || entry_kind == EntryKind::SymbolicLink {
            return None;
        }
        let tags_sig = self.0.tags;
        Some(AnyView::new(move || match tags_sig.try_get().flatten() {
            Some(Ok(list)) if !list.is_empty() => {
                let chips: Vec<AnyView> = list
                    .into_iter()
                    .map(|tag| {
                        AnyView::new(view! {
                            text(class = "gds-files-details__tag-chip") {{tag}}
                        })
                    })
                    .collect();
                AnyView::new(view! {
                    column(class = "gds-files-details__tags-section") {
                        text(class = "gds-files-details__label") {{i18n::text("tags-title")}}
                        row(class = "gds-files-details__tags-list") {
                            {chips}
                        }
                    }
                })
            }
            _ => AnyView::new(()),
        }))
    }

    fn view(&self, panel_chrome: bool) -> AnyView {
        install_details_stylesheet();
        let entry_sig = self.0.entry;
        let desc_ver = self.0.description_version;
        let cache_rev = self.0.cache_revision;
        let props = self.clone();
        let class_name = if panel_chrome {
            "gds-files-details"
        } else {
            "gds-files-properties-window"
        };
        let fallback_name = self
            .0
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.0.path.display().to_string());

        AnyView::new(view! {
            column(class = class_name) {
                {move || match entry_sig.try_get().unwrap_or(EntryState::Loading) {
                    EntryState::Loading => {
                        let hero = details_hero_view(
                            details_stage_icon_view(
                                FileIcon::plain(IconName::Folder),
                                gds::ui::IconCandidates::empty(),
                                true,
                            ),
                            &fallback_name,
                            panel_chrome,
                        );
                        let body = AnyView::new(view! {
                            column(class = "gds-files-collection-state") {
                                Spinner(label = i18n::text("loading"))
                                text(class = "gds-files-details__empty-text") {{i18n::text("loading")}}
                            }
                        });
                        Either::Left(Either::Left(details_content_view(hero, body)))
                    }
                    EntryState::Failed(message) => {
                        let retry_props = props.clone();
                        let hero = details_hero_view(
                            details_stage_icon_view(
                                FileIcon::plain(IconName::CircleAlert),
                                gds::ui::IconCandidates::empty(),
                                false,
                            ),
                            &fallback_name,
                            panel_chrome,
                        );
                        let body = AnyView::new(view! {
                            column(class = "gds-files-collection-state") {
                                text(class = "gds-files-details__empty-text") {{message}}
                                Button(
                                    variant = ButtonVariant::Outline,
                                    on:click = move |_| retry_props.reload(),
                                ) {{i18n::text("retry")}}
                            }
                        });
                        Either::Left(Either::Right(details_content_view(hero, body)))
                    }
                    EntryState::Ready(entry) => {
                        let _ = desc_ver.try_get();
                        let _ = cache_rev.try_get();
                        let cache = props.0.cache.clone();
                        let source = entry.inspection_source();
                        let snap = cache.request(&source, Request::Metadata);
                        let metadata_ref = match &snap.metadata {
                            InspectionState::Ready(meta) => Some(meta.as_ref()),
                            _ => None,
                        };
                        let icon = FileIcon::for_entry(&entry);
                        let candidates = FileIcon::candidates_for_entry(&entry);
                        let is_dir = FileIcon::is_directory(&entry);
                        let stage = if let Some(thumb_src) = entry
                            .desktop_icon_source(&cache)
                            .or_else(|| entry.thumbnail_source(&cache))
                        {
                            details_stage_media_view(
                                cache,
                                thumb_src,
                                icon,
                                candidates,
                                is_dir,
                            )
                        } else {
                            details_stage_icon_view(icon, candidates, is_dir)
                        };
                        let hero = details_hero_view(stage, entry.label(), panel_chrome);

                        let mut all_rows = props.base_rows(&entry);
                        if let Some(meta) = metadata_ref {
                            all_rows.extend(Self::fact_rows(meta));
                        }
                        let comment_view = props.comment_section(entry.kind);
                        let tags_view = props.tags_section(entry.kind);
                        let body = AnyView::new(view! {
                            column(class = "gds-files-details__rows") {
                                {all_rows}
                            }
                            {comment_view}
                            {tags_view}
                        });

                        Either::Right(details_content_view(hero, body))
                    }
                }}
            }
        })
    }
}

#[cfg(test)]
mod tests;
