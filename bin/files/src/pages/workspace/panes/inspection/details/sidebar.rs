//! Workspace details sidebar pane, cached single-item inspector, and static row views.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use gds::ui::capacity::CapacityBarProps;
use gds::ui::time::Timestamp;
use gds::ui::{DescriptionListProps, DescriptionSize, DescriptionValueAlign, IconName};
use gds::{i18n, t};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, on_cleanup_local};
use zgui::view;

use crate::entities::file::{
    directory::{Entry, EntryKind},
    ui::{EntryPresentation, FileIcon, UNKNOWN_VALUE},
};
use crate::entities::location::{Location, volumes};
use crate::pages::workspace::{
    projection::Geometry,
    state::{context::Context, model::Row},
};

use super::super::Inspection;
use super::super::artwork::row_icon_candidates;
use super::install_details_stylesheet;
use super::summary::{
    DetailsSelection, MultiSelectionSummary, details_content_view, details_hero_view,
    details_stage_icon_view, empty_details_state, metadata_row, summarize_details_selection,
    text_row,
};
use super::walkdir::{
    DirectoryMeasurement, MultiDirSizeJob, MultiDirSizeState, format_multi_dir_size,
};
use super::window::Properties;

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
            let location_row = text_row("place-location", location.display_address());
            let body = AnyView::new(view! {
                DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
                    {location_row}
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
            let orig_row = text_row(
                "recycle-original-location",
                entry.original_path.display().to_string(),
            );
            let deleted_row = metadata_row(
                "recycle-deleted-at",
                AnyView::new(view! { {Timestamp::new(entry.deleted_at)} }),
            );
            let size_row = text_row("size", size);
            let body = AnyView::new(view! {
                DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
                    {orig_row}
                    {deleted_row}
                    {size_row}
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
            let tag_row = text_row("tags-title", tag.clone());
            let body = AnyView::new(view! {
                DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
                    {tag_row}
                }
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::Archive(entry) => super::archive::render_archive_row_details(entry, candidates),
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
            let loc_row = text_row("place-location", entry.address.uri().to_owned());
            let modified_row = metadata_row(
                "modified",
                AnyView::new(view! { {Timestamp::new(entry.modified)} }),
            );
            let size_row = text_row("size", size);
            let body = AnyView::new(view! {
                DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
                    {loc_row}
                    {modified_row}
                    {size_row}
                }
            });
            AnyView::new(view! {
                column(class = "gds-files-details") {
                    {details_content_view(hero, body)}
                }
            })
        }
        Row::Volume(volume) => {
            let state = ctx.services().volumes.capacity(&volume.id);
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
            let browsable_mounts = volume.browsable_mount_points();
            let mounts = if browsable_mounts.is_empty() {
                i18n::text("device-not-mounted")
            } else {
                browsable_mounts
                    .into_iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let snapshot = ctx.services().volumes.snapshot_untracked();
            let vol_icon = crate::entities::location::volume_icon(volume, &snapshot);
            let hero = details_hero_view(
                details_stage_icon_view(FileIcon::plain(vol_icon), candidates, false),
                &volume.name,
                true,
            );
            let fs_row = text_row("volume-format", fs);
            let mounts_row = text_row("volume-default-mount", mounts);
            let body = AnyView::new(view! {
                DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
                    {fs_row}
                    {mounts_row}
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

fn cached_or_create_properties(
    cached_entry: &RefCell<Option<CachedDetailsEntry>>,
    path: &Path,
    changed: Option<ChangedStamp>,
    tags_enabled: bool,
    details_revision: u64,
    create: impl FnOnce() -> Properties,
) -> Properties {
    let cache_hit = cached_entry
        .borrow()
        .as_ref()
        .filter(|cached| cached.matches(path, changed, tags_enabled, details_revision))
        .map(|cached| cached.properties.clone());
    if let Some(hit) = cache_hit {
        return hit;
    }
    let created = create();
    replace_cached_details(
        cached_entry,
        Some(CachedDetailsEntry {
            path: path.to_path_buf(),
            changed,
            tags_enabled,
            details_revision,
            properties: created.clone(),
        }),
    );
    created
}

impl Inspection<'_> {
    pub(in crate::pages::workspace) fn toggle_details(&self) {
        let ctx = self.0;
        if !Geometry(ctx).details_permitted_untracked() {
            return;
        }
        ctx.chrome().details.update(|visible| *visible = !*visible);
        let visible = ctx.chrome().details.get_untracked();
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
        let details_rev = self.0.chrome().details_revision;
        let multi_dir_job = Rc::new(RefCell::new(MultiDirSizeJob::new()));
        let job_cleanup = Rc::clone(&multi_dir_job);
        let cache_cleanup = Rc::clone(&cached_entry);
        on_cleanup_local(move || {
            job_cleanup.borrow_mut().cancel_active();
            replace_cached_details(&cache_cleanup, None);
        });
        let multi_dir_sig = RwSignal::new_local(MultiDirSizeState::Loading);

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
                        MultiDirSizeJob::sync_measurement(
                            &multi_dir_job,
                            &ctx,
                            local_dirs,
                            multi_dir_sig,
                        );
                        metadata_row(
                            "size",
                            AnyView::new(view! {
                                text {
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
                        DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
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
                    let props = cached_or_create_properties(
                        &cached_entry,
                        &path_buf,
                        None,
                        tags_enabled,
                        rev,
                        || {
                            // Allocate per-selection signals in a dedicated child `Owner` parented
                            // to `ctx.services().owner` so cached `Properties` survive view re-runs while
                            // reclaiming arena slots immediately when the selection changes.
                            let cache = ctx.inspections().cache();
                            let scope = ctx.scope();
                            let child_owner = ctx.services().owner.child();
                            Properties::new_with_cache(
                                child_owner,
                                path_buf.clone(),
                                cache,
                                scope,
                                tags_enabled,
                                false,
                            )
                        },
                    );
                    return props.view(true);
                }
                _ => None,
            };

            if let Some(entry) = local_entry_or_place {
                let changed = entry.details.changed.map(ChangedStamp::from);
                let props = cached_or_create_properties(
                    &cached_entry,
                    &entry.path,
                    changed,
                    tags_enabled,
                    rev,
                    || {
                        let cache = ctx.inspections().cache();
                        let scope = ctx.scope();
                        let child_owner = ctx.services().owner.child();
                        Properties::from_entry(
                            child_owner,
                            entry.clone(),
                            cache,
                            scope,
                            tags_enabled,
                        )
                    },
                );
                return props.view(true);
            }

            replace_cached_details(&cached_entry, None);
            static_row_details(&ctx, row)
        })
    }
}
