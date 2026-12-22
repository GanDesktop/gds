//! File list, grid tile, and fallback icon/thumbnail artwork rendering.

use gds::appearance::icon_theme::IconStyle;
use gds::ui::thumbnail::{ThumbnailProps, ViewFn};
use gds::ui::{IconCandidates, IconName, IconProps, ThemedIconProps};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{Either, current_host, install_stylesheet};
use zgui::{include_css, view};

use crate::entities::file::{
    directory::{EntryKind, content_type_from_filename},
    ui::FileIcon,
};
use crate::entities::location::{Collection, Location, volume_icon_candidates};

use super::Inspection;
use crate::pages::workspace::{
    projection::virtual_entry::{
        AsVirtualEntry, virtual_entry_artwork, virtual_entry_icon_candidates,
    },
    state::{context::Context, model::Row},
};

const ARTWORK_SHEET: &str = "gds-files-workspace-artwork";

const ARTWORK_CSS: &str = include_css!("artwork.css");

pub(super) fn install_artwork_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(ARTWORK_SHEET, ARTWORK_CSS);
    }
}

pub(super) fn badge_pill_view(badge_icon: IconName, size: f32) -> AnyView {
    let badge_size = (size * 0.55).clamp(10.0, 28.0);
    AnyView::new(view! {
        box(class = "gds-files-artwork-badge", a11y:hidden = true) {
            Icon(name = badge_icon, size = badge_size)
        }
    })
}

pub(super) fn row_icon_candidates(ctx: &Context, row: &Row) -> IconCandidates {
    match row {
        Row::File(entry) => FileIcon::candidates_for_entry(entry),
        Row::Place(location) => location.icon_candidates(),
        Row::Volume(volume) => {
            let snapshot = ctx.services().volumes.snapshot_untracked();
            volume_icon_candidates(volume, &snapshot)
        }
        Row::Trash(entry) => match entry.kind {
            EntryKind::Directory => IconCandidates::from("folder"),
            EntryKind::File => {
                FileIcon::candidates_for_content(content_type_from_filename(&entry.name).as_ref())
            }
            EntryKind::SymbolicLink | EntryKind::Unknown => IconCandidates::empty(),
            EntryKind::Other => IconCandidates::from("application-octet-stream"),
        },
        Row::Remote(entry) => virtual_entry_icon_candidates(entry.as_virtual_entry()),
        Row::Archive(entry) => virtual_entry_icon_candidates(entry.as_virtual_entry()),
        Row::Tag(_) => Collection::Tags.icon_candidates(),
    }
}

pub(super) fn archive_row_icon(
    row: &crate::pages::workspace::state::model::ArchiveRow,
) -> FileIcon {
    let (base, badge, _) = virtual_entry_artwork(row.as_virtual_entry());
    let badge = if row.meta.encrypted {
        Some(IconName::Lock)
    } else {
        badge
    };
    match badge {
        Some(badge_icon) => FileIcon::badged(base, badge_icon),
        None => FileIcon::plain(base),
    }
}

pub(super) fn file_artwork_view(
    icon: FileIcon,
    candidates: IconCandidates,
    size: f32,
    is_directory: bool,
) -> AnyView {
    let badge_overlay = icon
        .badge()
        .map(|badge_icon| badge_pill_view(badge_icon, size));
    AnyView::new(view! {
        box(
            class = "gds-files-artwork-slot",
            style:width = format!("{size:.1}px"),
            style:height = format!("{size:.1}px"),
            attr:data-directory = is_directory.then(|| "true".to_owned()),
        ) {
            ThemedIcon(
                candidates = candidates,
                fallback = icon.base(),
                size = size,
                icon_style = IconStyle::Color,
            ) {}
            {badge_overlay}
        }
    })
}

impl Inspection<'_> {
    pub(in crate::pages::workspace) fn row_icon_candidates(&self, row: &Row) -> IconCandidates {
        row_icon_candidates(self.0, row)
    }

    pub(in crate::pages::workspace) fn row_artwork_with_selection(
        &self,
        row: &Row,
        size: f32,
        selected: Signal<f32, LocalStorage>,
    ) -> AnyView {
        self.artwork(row, size, selected)
    }

    pub(in crate::pages::workspace) fn tile_artwork(
        &self,
        row: &Row,
        icon_size: f32,
        selected: Signal<f32, LocalStorage>,
    ) -> AnyView {
        install_artwork_stylesheet();
        let is_directory = match row {
            Row::File(entry) => FileIcon::is_directory(entry),
            Row::Trash(entry) => entry.kind == EntryKind::Directory,
            Row::Remote(entry) => entry.kind == gds::service::remote::EntryKind::Directory,
            Row::Archive(entry) => entry.meta.kind == gds::service::archive::EntryKind::Directory,
            Row::Place(Location::Directory(_)) => true,
            _ => false,
        };
        let candidates = row_icon_candidates(self.0, row);

        if let Row::File(entry) = row {
            let cache = self.0.inspections().cache();
            if let Some(source) = entry
                .desktop_icon_source(&cache)
                .or_else(|| entry.thumbnail_source(&cache))
            {
                let icon = FileIcon::for_entry(entry);
                let badge_overlay = icon
                    .badge()
                    .map(|badge_icon| badge_pill_view(badge_icon, icon_size));
                let thumb_ref = NodeRef::new();
                #[cfg(test)]
                tests::record_tile_thumb_node(&entry.display_name, thumb_ref);
                return AnyView::new(Either::<_, ()>::Left(view! {
                    box(
                        node_ref = thumb_ref,
                        class = "gds-files-tile-thumb-wrap",
                        attr:data-directory = move || is_directory.then(|| "true".to_owned()),
                        attr:data-selected = move || (selected.get() > 0.5).then(|| "true".to_owned()),
                    ) {
                        Thumbnail(
                            cache = cache,
                            source = source,
                            fallback = ViewFn::new(move || {
                                file_artwork_view(icon, candidates.clone(), icon_size, is_directory)
                            }),
                            show_status = false,
                            class = "gds-files-tile-thumb",
                        ) {}
                        {badge_overlay}
                    }
                }));
            }
        }

        let icon = match row {
            Row::File(entry) => FileIcon::for_entry(entry),
            Row::Archive(entry) => archive_row_icon(entry),
            _ => FileIcon::plain(row.icon()),
        };
        let slot_ref = NodeRef::new();
        #[cfg(test)]
        tests::record_tile_fallback_node(&row.label(), slot_ref);
        AnyView::new(Either::<(), _>::Right(view! {
            box(
                node_ref = slot_ref,
                class = "gds-files-artwork-slot",
                style:width = format!("{icon_size:.1}px"),
                style:height = format!("{icon_size:.1}px"),
                attr:data-directory = move || is_directory.then(|| "true".to_owned()),
                attr:data-selected = move || (selected.get() > 0.5).then(|| "true".to_owned()),
            ) {
                {file_artwork_view(icon, candidates, icon_size, is_directory)}
            }
        }))
    }

    pub(in crate::pages::workspace) fn artwork(
        &self,
        row: &Row,
        size: f32,
        selected: Signal<f32, LocalStorage>,
    ) -> AnyView {
        install_artwork_stylesheet();
        let is_directory = match row {
            Row::File(entry) => FileIcon::is_directory(entry),
            Row::Trash(entry) => entry.kind == EntryKind::Directory,
            Row::Remote(entry) => entry.kind == gds::service::remote::EntryKind::Directory,
            Row::Archive(entry) => entry.meta.kind == gds::service::archive::EntryKind::Directory,
            Row::Place(Location::Directory(_)) => true,
            _ => false,
        };
        let candidates = row_icon_candidates(self.0, row);
        let inner = match row {
            Row::File(entry) => {
                let icon = FileIcon::for_entry(entry);
                let cache = self.0.inspections().cache();
                if let Some(source) = entry.desktop_icon_source(&cache).or_else(|| {
                    (size >= 32.0)
                        .then(|| entry.thumbnail_source(&cache))
                        .flatten()
                }) {
                    let badge_overlay = icon
                        .badge()
                        .map(|badge_icon| badge_pill_view(badge_icon, size));
                    AnyView::new(Either::<_, ()>::Left(view! {
                        box(
                            class = "gds-files-artwork-slot",
                            style:width = format!("{size:.1}px"),
                            style:height = format!("{size:.1}px"),
                            attr:data-directory = move || is_directory.then(|| "true".to_owned()),
                        ) {
                            box(class = "gds-files-artwork-thumb") {
                                Thumbnail(
                                    cache = cache,
                                    source = source,
                                    fallback = ViewFn::new(move || {
                                        file_artwork_view(
                                            icon,
                                            candidates.clone(),
                                            size,
                                            is_directory,
                                        )
                                    }),
                                    show_status = false,
                                )
                            }
                            {badge_overlay}
                        }
                    }))
                } else {
                    file_artwork_view(icon, candidates, size, is_directory)
                }
            }
            Row::Trash(_) => {
                file_artwork_view(FileIcon::plain(row.icon()), candidates, size, is_directory)
            }
            Row::Archive(entry) => {
                file_artwork_view(archive_row_icon(entry), candidates, size, is_directory)
            }
            _ => file_artwork_view(FileIcon::plain(row.icon()), candidates, size, is_directory),
        };

        AnyView::new(view! {
            box(
                class = "gds-files-artwork-slot",
                style:width = format!("{size:.1}px"),
                style:height = format!("{size:.1}px"),
                attr:data-directory = is_directory.then(|| "true".to_owned()),
                attr:data-selected = move || (selected.get() > 0.5).then(|| "true".to_owned()),
            ) {
                {inner}
            }
        })
    }
}

#[cfg(test)]
pub(in crate::pages::workspace) mod tests;
