//! Shared details layout primitives, metadata rows, and selection summarization.

use std::path::PathBuf;

use gds::i18n;
use gds::service::file_inspection::{FileFacts, Metadata, Source as InspectionSource};
use gds::service::file_tags;
use gds::ui::feedback::tooltip::HintTooltipProps;
use gds::ui::file_inspection::Cache;
use gds::ui::thumbnail::{ThumbnailProps, ViewFn};
use gds::ui::time::Timestamp;
use gds::ui::{DescriptionRowProps, EmptyStateProps, IconName, TagProps, TagSize, ThemedIconProps};
use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthStr as _;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal};
use zgui::view;
use zgui::view::Either;

use crate::entities::file::{
    directory::{self, Entry, EntryKind},
    ui::{EntryPresentation, FileIcon, UNKNOWN_VALUE},
};
use crate::entities::location::Location;
use crate::pages::workspace::state::model::{Row, Tab};

use super::super::artwork::{badge_pill_view, file_artwork_view};
use super::super::info;

pub(super) fn metadata_row(label_key: &'static str, value: AnyView) -> AnyView {
    AnyView::new(view! {
        DescriptionRow(label = Signal::derive_local(move || i18n::text(label_key))) {
            {value}
        }
    })
}

pub(super) fn text_row(label_key: &'static str, value: String) -> AnyView {
    metadata_row(
        label_key,
        AnyView::new(view! {
            text {{value}}
        }),
    )
}

/// Format a title for the fixed 2-line details slot (`max_cols` display width units across two
/// lines), preserving the trailing extension/suffix via middle ellipsis when clamping 3+ line
/// names and reporting whether a hover tooltip should expose the full unabbreviated title.
pub(in super::super) fn format_two_line_title(name: &str, max_cols: usize) -> (String, bool) {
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

pub(super) fn details_stage_media_view(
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
    super::super::artwork::tests::record_details_thumb_node(thumb_wrap_ref);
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

pub(super) fn details_stage_icon_view(
    icon: FileIcon,
    candidates: gds::ui::IconCandidates,
    is_directory: bool,
) -> AnyView {
    let thumb_wrap_ref = NodeRef::new();
    let fallback_ref = NodeRef::new();
    #[cfg(test)]
    {
        super::super::artwork::tests::record_details_thumb_node(thumb_wrap_ref);
        super::super::artwork::tests::record_details_fallback_node(fallback_ref);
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

pub(super) fn details_hero_view(stage: AnyView, full_title: &str, panel_chrome: bool) -> AnyView {
    let max_cols = if panel_chrome { 48 } else { 72 };
    let (display_title, show_tooltip) = format_two_line_title(full_title, max_cols);
    let title_slot_ref = NodeRef::new();
    #[cfg(test)]
    super::super::artwork::tests::record_details_title_slot_node(title_slot_ref);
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

pub(super) fn details_content_view(hero: AnyView, body: AnyView) -> AnyView {
    let body_ref = NodeRef::new();
    #[cfg(test)]
    super::super::artwork::tests::record_details_body_node(body_ref);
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

pub(super) fn empty_details_state(icon: IconName, text: String) -> AnyView {
    AnyView::new(view! {
        EmptyState(
            icon = icon,
            icon_size = 28.0,
            description = text,
            class = "gds-files-details__empty",
        )
    })
}

#[derive(Default)]
pub(super) struct MultiSelectionSummary {
    pub(super) count: usize,
    pub(super) file_bytes: u64,
    pub(super) folders: usize,
    pub(super) files: usize,
    pub(super) links: usize,
    pub(super) local_dirs: Vec<PathBuf>,
    pub(super) has_unsized_non_local: bool,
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
            Row::Archive(e) => match e.meta.kind {
                gds::service::archive::EntryKind::Directory => {
                    self.folders += 1;
                    self.has_unsized_non_local = true;
                }
                gds::service::archive::EntryKind::SymbolicLink => {
                    self.links += 1;
                }
                gds::service::archive::EntryKind::File
                | gds::service::archive::EntryKind::Other => {
                    self.files += 1;
                    if let Some(bytes) = e.meta.size {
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

pub(super) enum DetailsSelection {
    Hidden,
    Empty,
    Single(Box<Row>),
    Multiple(MultiSelectionSummary),
}

pub(super) fn summarize_details_selection(tab: &Tab) -> DetailsSelection {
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

fn format_label(entry: &Entry) -> Option<String> {
    let detailed = EntryPresentation::detailed_type(entry);
    (!detailed.is_empty() && detailed != UNKNOWN_VALUE).then_some(detailed)
}

pub(super) fn base_rows(entry: &Entry, extended: file_tags::ExtendedMetadata) -> Vec<AnyView> {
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
    if let Some(format) = format_label(entry) {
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

pub(super) fn fact_rows(metadata: &Metadata) -> Vec<AnyView> {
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

pub(super) fn comment_section(
    entry_kind: EntryKind,
    comment_sig: RwSignal<Option<Result<Option<String>, String>>, LocalStorage>,
) -> Option<AnyView> {
    if !cfg!(target_os = "linux") || entry_kind == EntryKind::SymbolicLink {
        return None;
    }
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

pub(super) fn tags_section(
    tags_enabled: bool,
    entry_kind: EntryKind,
    tags_sig: RwSignal<Option<Result<Vec<String>, String>>, LocalStorage>,
) -> Option<AnyView> {
    if !tags_enabled || entry_kind == EntryKind::SymbolicLink {
        return None;
    }
    Some(AnyView::new(move || match tags_sig.try_get().flatten() {
        Some(Ok(list)) if !list.is_empty() => {
            let chips: Vec<AnyView> = list
                .into_iter()
                .map(|tag| {
                    AnyView::new(view! {
                        Tag(pill = true, outline = true, size = TagSize::Sm) {
                            {tag}
                        }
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
