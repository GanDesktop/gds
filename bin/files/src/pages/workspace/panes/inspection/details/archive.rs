//! Static metadata inspector rendering for virtual archive entry rows.

use gds::i18n;
use gds::service::archive::EntryKind;
use gds::ui::time::Timestamp;
use gds::ui::{DescriptionListProps, DescriptionSize, DescriptionValueAlign, IconCandidates};
use zgui::prelude::*;
use zgui::view;

use super::super::artwork::archive_row_icon;
use super::summary::{
    details_content_view, details_hero_view, details_stage_icon_view, metadata_row, text_row,
};
use crate::entities::file::ui::{EntryPresentation, UNKNOWN_VALUE};
use crate::pages::workspace::{
    projection::virtual_entry::{AsVirtualEntry, virtual_entry_type_label},
    state::model::ArchiveRow,
};

pub(super) fn render_archive_row_details(row: &ArchiveRow, candidates: IconCandidates) -> AnyView {
    let view_meta = row.as_virtual_entry();
    let is_dir = row.meta.kind == EntryKind::Directory;
    let icon = archive_row_icon(row);
    let hero = details_hero_view(
        details_stage_icon_view(icon, candidates, is_dir),
        &row.meta.name,
        true,
    );

    let mut rows = vec![
        text_row(
            "details-archive-inner-path",
            row.address.inner().as_str().to_owned(),
        ),
        text_row("type", virtual_entry_type_label(view_meta)),
        text_row(
            "size",
            if is_dir {
                UNKNOWN_VALUE.to_owned()
            } else {
                row.meta
                    .size
                    .map_or_else(|| UNKNOWN_VALUE.to_owned(), EntryPresentation::format_size)
            },
        ),
    ];

    if !is_dir || row.meta.compressed_size.is_some() {
        rows.push(text_row(
            "details-archive-compressed-size",
            row.meta
                .compressed_size
                .map_or_else(|| UNKNOWN_VALUE.to_owned(), EntryPresentation::format_size),
        ));
    }

    if let (Some(original), Some(compressed)) = (row.meta.size, row.meta.compressed_size)
        && original > 0
    {
        let ratio = (compressed as f64 / original as f64) * 100.0;
        rows.push(text_row("details-archive-ratio", format!("{ratio:.1}%")));
    }

    rows.push(metadata_row(
        "modified",
        AnyView::new(view! { {Timestamp::new(row.meta.modified)} }),
    ));

    if let Some(method) = &row.meta.compression_method {
        rows.push(text_row("details-archive-method", method.clone()));
    }

    rows.push(text_row(
        "details-archive-encrypted",
        i18n::text(if row.meta.encrypted {
            "details-yes"
        } else {
            "details-no"
        }),
    ));

    if let Some(target) = &row.meta.symlink_target {
        rows.push(text_row("details-target", target.clone()));
    }

    let body = AnyView::new(view! {
        DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
            {rows}
        }
    });
    AnyView::new(view! {
        column(class = "gds-files-details") {
            {details_content_view(hero, body)}
        }
    })
}
