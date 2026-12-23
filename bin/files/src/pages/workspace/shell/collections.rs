//! Page-specific table metadata uses each domain's own values and service state.

mod network;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gds::service::remote;
use gds::ui::button::{ButtonSize, ButtonVariant};
use gds::ui::capacity::CapacityBarProps;
use gds::ui::feedback::tooltip::{HintTooltipProps, wrap_tokens};
use gds::ui::menu::MenuFocusParkProps;
use gds::ui::page::PageNoticeProps;
use gds::ui::time::Timestamp;
use gds::ui::{
    BannerTone, EmptyStateProps, IconName, IconProps, InlineBannerProps, SpinnerProps,
    ThemedIconProps,
};
use gds::{i18n, t};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{EventCx, current_host, events, install_stylesheet};
use zgui::vocab::{Role, SharedString};
use zgui::{include_css, view};
use zgui_ui::{
    ButtonProps, DropdownMenuContentProps, DropdownMenuProps, DropdownMenuTriggerProps,
    MenuCheckboxItemProps,
};
use zgui_ui_primitives::Binding;

use crate::entities::file::{
    columns::Column,
    directory::{EntryKind, content_type_from_filename},
    sorting::Direction,
    ui::{EntryPresentation, FileIcon, UNKNOWN_VALUE},
};
use crate::entities::location::{Location, scheme::TagAddress, volumes};

use super::keyboard::Keyboard;
use crate::pages::workspace::{
    navigation::Navigator,
    operations::{DeviceOps, Dispatch},
    panes::Inspection,
    projection::{
        Geometry, Rows, UiState,
        virtual_entry::{AsVirtualEntry, virtual_entry_artwork, virtual_entry_type_label},
    },
    state::{
        context::Context,
        model::{Contents, Row},
    },
};

const SURFACES_SHEET: &str = "gds-files-workspace-surfaces";
pub(super) const COLLECTION_MAX_COLUMNS: usize = 5;

pub(super) enum HeaderSortState {
    Unsortable,
    Inactive,
    Active { ascending: bool },
}

pub(super) fn column_header_content(
    label: String,
    label_class: &'static str,
    sort_class: &'static str,
    sort: HeaderSortState,
    align_end: bool,
) -> AnyView {
    let label_node = AnyView::new(view! {
        text(class = label_class) {{label}}
    });
    let sort_indicator = match sort {
        HeaderSortState::Unsortable => None,
        HeaderSortState::Inactive => Some(AnyView::new(view! {
            column(class = sort_class, a11y:hidden = true) {
                column(style:align-items = "center", style:justify-content = "center") {
                    Icon(name = IconName::ChevronUp, size = 8.0) {}
                    Icon(name = IconName::ChevronDown, size = 8.0) {}
                }
            }
        })),
        HeaderSortState::Active { ascending } => {
            let icon = if ascending {
                IconName::ChevronUp
            } else {
                IconName::ChevronDown
            };
            Some(AnyView::new(view! {
                column(
                    class = sort_class,
                    attr:data-active = "true",
                    a11y:hidden = true,
                ) {
                    Icon(name = icon, size = 12.0)
                }
            }))
        }
    };
    if align_end {
        AnyView::new(view! {
            {sort_indicator}
            {label_node}
        })
    } else {
        AnyView::new(view! {
            {label_node}
            {sort_indicator}
        })
    }
}

pub(super) const fn collection_column_class(index: usize) -> &'static str {
    match index {
        0 => "gds-files-col-0",
        1 => "gds-files-col-1",
        2 => "gds-files-col-2",
        3 => "gds-files-col-3",
        _ => "gds-files-col-4",
    }
}

const SURFACES_CSS: &str = include_css!("collections.css");

fn install_surfaces_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(SURFACES_SHEET, SURFACES_CSS);
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CollectionBodyState {
    icon: Option<IconName>,
    title: String,
    detail: Option<String>,
    retry: bool,
    loading: bool,
    reconnect: bool,
}

impl CollectionBodyState {
    fn for_context(ctx: &Context) -> Option<Self> {
        let (location, unavailable, is_volumes, empty_rows) = ctx.read(|state| {
            let tab = state.tab();
            let location = tab.navigation.location().clone();
            let (unavailable, is_volumes) = match &tab.contents {
                Contents::Unavailable(msg) => (Some(msg.clone()), false),
                Contents::Volumes => (None, true),
                _ => (None, false),
            };
            (location, unavailable, is_volumes, tab.rows.is_empty())
        });

        if let Some(error) = unavailable {
            return Some(match &location {
                Location::Trash => Self {
                    icon: Some(IconName::Trash),
                    title: i18n::text("recycle-load-failed"),
                    detail: Some(error),
                    retry: true,
                    loading: false,
                    reconnect: false,
                },
                Location::Tags(_) => {
                    let enabled = ctx.services().preferences.state().with(|p| p.tags.enabled);
                    Self {
                        icon: Some(IconName::Tag),
                        title: if enabled {
                            i18n::text("tags-unavailable")
                        } else {
                            i18n::text("tags-disabled")
                        },
                        detail: enabled.then_some(error),
                        retry: enabled,
                        loading: false,
                        reconnect: false,
                    }
                }
                Location::Volumes => Self {
                    icon: Some(IconName::HardDrive),
                    title: i18n::text("device-operation-failed"),
                    detail: Some(error),
                    retry: true,
                    loading: false,
                    reconnect: false,
                },
                Location::Volume { identity, .. } => {
                    let attached = Rows(ctx).volume_at_location(identity).is_some();
                    Self {
                        icon: Some(IconName::HardDrive),
                        title: if attached {
                            error.clone()
                        } else {
                            i18n::text("device-disconnected")
                        },
                        detail: (!attached).then_some(error),
                        retry: attached,
                        loading: false,
                        reconnect: !attached,
                    }
                }
                Location::Archive(_) => Self {
                    icon: Some(IconName::FileArchive),
                    title: error,
                    detail: None,
                    retry: true,
                    loading: false,
                    reconnect: false,
                },
                _ => Self {
                    icon: Some(IconName::CircleAlert),
                    title: error,
                    detail: None,
                    retry: true,
                    loading: false,
                    reconnect: false,
                },
            });
        }

        if is_volumes && empty_rows {
            if ctx.services().volumes.discovering() {
                return Some(Self {
                    icon: None,
                    title: i18n::text("device-discovering"),
                    detail: None,
                    retry: false,
                    loading: true,
                    reconnect: false,
                });
            }
            if let Some(error) = ctx.services().volumes.error() {
                return Some(Self {
                    icon: Some(IconName::HardDrive),
                    title: i18n::text("device-operation-failed"),
                    detail: Some(error),
                    retry: true,
                    loading: false,
                    reconnect: false,
                });
            }
        }

        None
    }

    pub(super) fn view(self, ctx: &Context) -> AnyView {
        install_surfaces_stylesheet();
        let retry_ctx = ctx.clone();
        let reconnect_ctx = ctx.clone();
        let title_for_spinner = self.title.clone();
        let (icon, media) = if self.loading {
            (
                None,
                Some(AnyView::new(view! {
                    Spinner(size = 28.0, label = title_for_spinner)
                })),
            )
        } else {
            (self.icon, None)
        };

        let action_view = if self.reconnect {
            Some(AnyView::new(view! {
                Button(
                    variant = ButtonVariant::Outline,
                    on:click = move |_| DeviceOps(&reconnect_ctx).reconnect_volume(),
                ) {{i18n::text("device-reconnect")}}
            }))
        } else if self.retry {
            Some(AnyView::new(view! {
                Button(
                    variant = ButtonVariant::Outline,
                    on:click = move |_| Navigator(&retry_ctx).refresh(),
                ) {{i18n::text("retry")}}
            }))
        } else {
            None
        };

        match self.detail {
            Some(detail) => AnyView::new(view! {
                EmptyState(
                    icon = icon,
                    icon_size = 32.0,
                    media = media,
                    title = self.title,
                    description = detail,
                    action = action_view,
                    class = "gds-files-collection-state",
                )
            }),
            None => AnyView::new(view! {
                EmptyState(
                    icon = icon,
                    icon_size = 32.0,
                    media = media,
                    title = self.title,
                    action = action_view,
                    class = "gds-files-collection-state",
                )
            }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoticeSurface {
    Other,
    Tags,
    Volumes,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectionTable {
    Location,
    Trash,
    TagCatalogue,
    Remote,
    Archive,
    Volumes,
}

impl CollectionTable {
    fn for_tab(contents: &Contents, rows: &[Row]) -> Option<Self> {
        match contents {
            Contents::Places(_) | Contents::Recent(_) => Some(Self::Location),
            Contents::Trash(_) => Some(Self::Trash),
            Contents::Tags { .. } => {
                // Pure tag catalogues never show file metadata columns (testing.md:73).
                if rows.iter().any(|row| matches!(row, Row::File(_))) {
                    Some(Self::Location)
                } else {
                    Some(Self::TagCatalogue)
                }
            }
            Contents::Remote { .. } => Some(Self::Remote),
            Contents::Archive { .. } => Some(Self::Archive),
            Contents::Volumes => Some(Self::Volumes),
            Contents::Directory
            | Contents::EmptyRemote
            | Contents::EmptyArchive
            | Contents::Unavailable(_)
            | Contents::Network { .. } => None,
        }
    }

    const fn column_ids(self) -> &'static [&'static str] {
        match self {
            Self::Location => &["name", "modified", "type", "size", "place-location"],
            Self::Trash => &[
                "name",
                "recycle-original-location",
                "recycle-deleted-at",
                "size",
            ],
            Self::TagCatalogue => &["name"],
            Self::Remote => &["name", "modified", "type", "size"],
            Self::Archive => &[
                "name",
                "modified",
                "type",
                "size",
                "archive-compressed-size",
            ],
            Self::Volumes => &[
                "name",
                "volume-format",
                "volume-space",
                "volume-default-mount",
            ],
        }
    }

    fn widths(self, viewport: f32, compact: bool) -> Vec<f32> {
        match self {
            Self::Location => {
                let modified_w = if compact { 140.0 } else { 160.0 };
                let type_w = if compact { 96.0 } else { 110.0 };
                let size_w = if compact { 88.0 } else { 100.0 };
                let loc_min = if compact { 180.0 } else { 240.0 };
                let fixed = modified_w + type_w + size_w;
                let remaining = (viewport - fixed).max(180.0 + loc_min);
                let name_w = (remaining * 0.45).max(180.0);
                let loc_w = (viewport - fixed - name_w).max(loc_min);
                vec![name_w, modified_w, type_w, size_w, loc_w]
            }
            Self::Trash => {
                let orig_min = if compact { 170.0 } else { 240.0 };
                let deleted_w = if compact { 140.0 } else { 160.0 };
                let size_w = if compact { 96.0 } else { 120.0 };
                let fixed = deleted_w + size_w;
                let remaining = (viewport - fixed).max(200.0 + orig_min);
                let name_w = (remaining * 0.46).max(200.0);
                let orig_w = (viewport - fixed - name_w).max(orig_min);
                vec![name_w, orig_w, deleted_w, size_w]
            }
            Self::TagCatalogue => vec![viewport],
            Self::Remote => {
                let modified_w = if compact { 140.0 } else { 170.0 };
                let type_w = if compact { 100.0 } else { 120.0 };
                let size_w = if compact { 90.0 } else { 110.0 };
                let name_w = (viewport - modified_w - type_w - size_w).max(200.0);
                vec![name_w, modified_w, type_w, size_w]
            }
            Self::Archive => {
                let modified_w = if compact { 132.0 } else { 156.0 };
                let type_w = if compact { 92.0 } else { 108.0 };
                let size_w = if compact { 84.0 } else { 96.0 };
                let compressed_w = if compact { 92.0 } else { 112.0 };
                let fixed = modified_w + type_w + size_w + compressed_w;
                let name_w = (viewport - fixed).max(180.0);
                vec![name_w, modified_w, type_w, size_w, compressed_w]
            }
            Self::Volumes => {
                let format_w = if compact { 90.0 } else { 110.0 };
                let space_w = if compact { 170.0 } else { 220.0 };
                let mount_w = if compact { 160.0 } else { 210.0 };
                let name_w = (viewport - format_w - space_w - mount_w).max(180.0);
                vec![name_w, format_w, space_w, mount_w]
            }
        }
    }

    fn columns(self, viewport: f32, compact: bool) -> Vec<(&'static str, f32)> {
        self.column_ids()
            .iter()
            .copied()
            .zip(self.widths(viewport, compact))
            .collect()
    }
}

fn collection_artwork(
    base: IconName,
    candidates: gds::ui::IconCandidates,
    badge: Option<IconName>,
    is_directory: bool,
    selected: Signal<bool, LocalStorage>,
) -> AnyView {
    let badge_view = badge.map(|badge_icon| {
        view! {
            box(class = "gds-files-collection-artwork__badge") {
                Icon(name = badge_icon, size = 10.0)
            }
        }
        .into_view()
    });
    AnyView::new(view! {
        box(
            class = "gds-files-collection-artwork",
            attr:data-directory = is_directory.then(|| "true".to_owned()),
            attr:data-selected = move || selected.get().then(|| "true".to_owned()),
        ) {
            ThemedIcon(
                candidates = candidates,
                fallback = base,
                size = 18.0,
                icon_style = gds::appearance::icon_theme::IconStyle::Color,
            ) {}
            {badge_view}
        }
    })
}

struct CollectionNameRow<'a> {
    ctx: &'a Context,
    index: usize,
    selected: Signal<bool, LocalStorage>,
    is_cut: Signal<bool, LocalStorage>,
    description: Option<&'a str>,
}

fn collection_name_label(label: String, row: &CollectionNameRow<'_>) -> AnyView {
    let a11y_value = SharedString::from(label.clone());
    let selected = row.selected;
    let is_cut = row.is_cut;
    let index = row.index;
    let select_ctx = row.ctx.clone();
    let open_ctx = row.ctx.clone();
    let desc_attrs = row.description.map_or_else(Attrs::new, |desc| {
        Attrs::new()
            .a11y_from(A11yBinding::unspecified().description(SharedString::from(desc.to_owned())))
    });
    AnyView::new(view! {
        row(class = "gds-files-row-name-group") {
            text(
                class = "gds-files-collection-cell__name",
                a11y:role = Role::Label,
                a11y:value = a11y_value,
                a11y:selected = move || selected.get(),
                {..desc_attrs},
                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                    ev.stop_propagation();
                    Keyboard(&select_ctx).select_row(index, ev.modifiers);
                    select_ctx.focus_content();
                },
                on:double_click = move |ev: &mut EventCx<'_, events::DoubleClick>| {
                    ev.stop_propagation();
                    Dispatch(&open_ctx).open_row(index, false);
                },
            ) {{label}}
            Show(when = move || is_cut.get()) {
                Icon(
                    name = IconName::Scissors,
                    size = 12.0,
                    class = "gds-files-cut-indicator"
                ) {}
            }
        }
    })
}

fn name_cell_view(
    artwork: AnyView,
    label: String,
    tooltip: Option<String>,
    row: &CollectionNameRow<'_>,
    col_class: &'static str,
) -> AnyView {
    let tip = tooltip.unwrap_or_else(|| wrap_tokens(&label));
    let name_label = collection_name_label(label, row);

    let inner = AnyView::new(view! {
        row(
            class = format!("gds-files-collection-cell {col_class}"),
        ) {
            {artwork}
            {name_label}
        }
    });
    AnyView::new(view! {
        HintTooltip(text = tip, trigger_class = col_class) {
            {inner}
        }
    })
}

fn meta_text_cell(
    text: String,
    right_aligned: bool,
    emphasis: bool,
    tooltip: Option<String>,
    col_index: usize,
) -> AnyView {
    let label = view! {
        text(
            class = "gds-files-collection-cell__text",
            attr:data-align = right_aligned.then(|| "end".to_owned()),
            attr:data-emphasis = emphasis.then(|| "true".to_owned()),
        ) {{text}}
    };
    let align_attr = right_aligned.then(|| "end".to_owned());
    let col_class = collection_column_class(col_index);

    let cell = AnyView::new(view! {
        row(
            class = format!("gds-files-collection-cell gds-files-collection-cell--meta {col_class}"),
            attr:data-align = align_attr,
        ) {
            {label}
        }
    });
    match tooltip {
        Some(tip) => AnyView::new(view! {
            HintTooltip(text = tip, trigger_class = col_class) {
                {cell}
            }
        }),
        None => cell,
    }
}

fn timestamp_cell(value: Option<SystemTime>, col_index: usize) -> AnyView {
    let ts_view = view! { {Timestamp::new(value)} };
    let col_class = collection_column_class(col_index);

    AnyView::new(view! {
        row(
            class = format!("gds-files-collection-cell gds-files-collection-cell--meta {col_class}"),
        ) {
            {ts_view}
        }
    })
}

fn fallback_place_type_label(location: &Location) -> String {
    match location {
        Location::Directory(_) | Location::Volume { .. } | Location::Remote(_) => {
            i18n::text("kind-directory")
        }
        Location::Archive(_) => i18n::text("content-archive"),
        Location::Tags(_) => i18n::text("tags-title"),
        Location::Network => i18n::text("network"),
        Location::Trash => i18n::text("trash"),
        Location::Volumes => i18n::text("volumes"),
        Location::Recent | Location::Favorites => i18n::text("locations"),
    }
}

fn trash_entry_artwork(
    entry: &crate::features::file_operations::recycle::Entry,
) -> (IconName, Option<IconName>, bool) {
    match entry.kind {
        EntryKind::Directory => (IconName::Folder, None, true),
        EntryKind::SymbolicLink => (IconName::Link, None, false),
        EntryKind::File => {
            let category = content_type_from_filename(&entry.name).map(|ct| ct.category);
            (FileIcon::category_icon(category), None, false)
        }
        EntryKind::Other | EntryKind::Unknown => (IconName::File, None, false),
    }
}

fn volume_device_icon(volume: &volumes::Volume, snapshot: &volumes::Snapshot) -> IconName {
    crate::entities::location::volume_icon(volume, snapshot)
}

fn active_mount_point(ctx: &Context, volume: &volumes::Volume) -> Option<PathBuf> {
    let preferred = volume.id.stable.as_ref().and_then(|id| {
        ctx.services()
            .preferences
            .snapshot()
            .files
            .volume_mount_points
            .get(id)
            .cloned()
    });
    volume
        .active_mount_point(preferred.as_deref())
        .map(Path::to_path_buf)
}

fn volume_capacity_cell(
    ctx: &Context,
    volume: &volumes::Volume,
    selected: Signal<bool, LocalStorage>,
    col_index: usize,
) -> AnyView {
    let state = ctx.services().volumes.capacity(&volume.id);
    let (label, fraction, unavailable) = match state {
        None | Some(volumes::CapacityState::Loading) => {
            if volume.locked {
                (i18n::text("device-locked"), None, true)
            } else if volume.mount_points.is_empty() {
                (i18n::text("device-not-mounted"), None, true)
            } else {
                (i18n::text("device-capacity-loading"), None, false)
            }
        }
        Some(volumes::CapacityState::Ready(capacity)) => {
            let available = EntryPresentation::format_size(capacity.available);
            let total = EntryPresentation::format_size(capacity.total);
            (
                t!("device-capacity", available, total),
                Some(capacity.unavailable_fraction()),
                false,
            )
        }
        Some(volumes::CapacityState::Unavailable(reason)) => {
            let message = if volume.mount_points.is_empty() {
                i18n::text("device-not-mounted")
            } else {
                reason
            };
            (message, None, true)
        }
    };

    let col_class = collection_column_class(col_index);

    AnyView::new(view! {
        row(
            class = format!("gds-files-collection-cell {col_class}"),
        ) {
            CapacityBar(
                label = label,
                fraction = fraction,
                unavailable = unavailable,
                selected = selected,
            )
        }
    })
}

fn volume_mount_point_cell(ctx: &Context, volume: &volumes::Volume, col_index: usize) -> AnyView {
    let mount_points: Vec<PathBuf> = volume
        .browsable_mount_points()
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    if mount_points.is_empty() {
        let text = if !volume.mountable && volume.filesystem.is_empty() {
            i18n::text("device-not-browsable")
        } else {
            i18n::text("device-not-mounted")
        };
        return meta_text_cell(text, false, false, None, col_index);
    }

    if mount_points.len() == 1 {
        let path_text = mount_points[0].display().to_string();
        let tooltip = wrap_tokens(&path_text);
        return meta_text_cell(path_text, false, true, Some(tooltip), col_index);
    }

    let current = active_mount_point(ctx, volume);
    let current_label = current
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| UNKNOWN_VALUE.to_owned());
    let stable_id = volume.id.stable.clone();
    let can_select = stable_id.is_some();

    let menu_ctx = ctx.clone();
    let col_class = collection_column_class(col_index);

    let cell = AnyView::new(view! {
        row(
            class = format!("gds-files-collection-cell gds-files-collection-cell--mount {col_class}"),
        ) {
            DropdownMenu {
                DropdownMenuTrigger(
                    variant = ButtonVariant::Outline,
                    size = ButtonSize::Sm,
                    class = "gds-files-collection-mount-picker",
                    on:pointer_down = move |ev| ev.stop_propagation(),
                    on:click = move |ev| ev.stop_propagation(),
                ) {
                    row(style:gap = "4px", style:min-width = "0") {
                        text(class = "gds-files-collection-mount-picker__label") {{current_label}}
                        Icon(name = IconName::ChevronDown) {}
                    }
                }
                DropdownMenuContent(class = "gds-menu-content") {
                    MenuFocusPark {}
                    {mount_points
                        .iter()
                        .map(|mount| {
                            let is_current = current.as_ref() == Some(mount);
                            let label = mount.display().to_string();
                            let target_mount = mount.clone();
                            let c = menu_ctx.clone();
                            let stable = stable_id.clone();
                            AnyView::new(view! {
                                MenuCheckboxItem(
                                    default_checked = is_current,
                                    disabled = !can_select,
                                    on_change = UnsyncCallback::new(move |_| {
                                        if let Some(id) = stable.clone() {
                                            let chosen = target_mount.clone();
                                            c.edit_preferences(|prefs| {
                                                prefs.files.volume_mount_points.insert(id, chosen);
                                            });
                                            c.changed();
                                        }
                                    }),
                                ) {
                                    {label}
                                }
                            })
                        })
                        .collect::<Vec<_>>()}
                }
            }
        }
    });

    if can_select {
        cell
    } else {
        AnyView::new(view! {
            HintTooltip(text = i18n::text("volume-default-unavailable"), trigger_class = col_class) {
                {cell}
            }
        })
    }
}

fn collection_notice(ctx: &Context) -> Option<AnyView> {
    install_surfaces_stylesheet();
    let (location, surface, has_rows) = ctx.read(|state| {
        let tab = state.tab();
        let surface = match &tab.contents {
            Contents::Tags { .. } => NoticeSurface::Tags,
            Contents::Volumes => NoticeSurface::Volumes,
            _ => NoticeSurface::Other,
        };
        (
            tab.navigation.location().clone(),
            surface,
            !tab.rows.is_empty(),
        )
    });

    if matches!(location, Location::Tags(_))
        && !ctx.services().preferences.state().with(|p| p.tags.enabled)
        && surface == NoticeSurface::Tags
    {
        let c = ctx.clone();
        let actions = AnyView::new(view! {
            Button(
                variant = ButtonVariant::Outline,
                on:click = move |_| UiState(&c).show_settings(),
            ) {{i18n::text("settings")}}
        });
        return Some(AnyView::new(view! {
            PageNotice {
                InlineBanner(
                    tone = BannerTone::Info,
                    icon = IconName::Tag,
                    compact = true,
                    summary = Signal::stored_local(i18n::text("tags-disabled")),
                    actions = actions,
                    class = "gds-files-collection-notice",
                )
            }
        }));
    }

    if surface == NoticeSurface::Volumes && has_rows {
        if let Some(error) = ctx.services().volumes.error() {
            let c = ctx.clone();
            let actions = AnyView::new(view! {
                Button(
                    variant = ButtonVariant::Outline,
                    on:click = move |_| Navigator(&c).refresh(),
                ) {{i18n::text("retry")}}
            });
            return Some(AnyView::new(view! {
                PageNotice {
                    InlineBanner(
                        tone = BannerTone::Error,
                        compact = true,
                        summary = Signal::stored_local(error),
                        actions = actions,
                        class = "gds-files-collection-notice gds-files-collection-notice--error",
                    )
                }
            }));
        }
        if ctx.services().volumes.discovering() {
            let discovering_label = i18n::text("device-discovering");
            return Some(AnyView::new(view! {
                PageNotice {
                    InlineBanner(
                        tone = BannerTone::Info,
                        compact = true,
                        class = "gds-files-collection-notice gds-files-notice--loading",
                    ) {
                        row(class = "gds-files-collection-notice__lead") {
                            Spinner(label = discovering_label.clone())
                            text(class = "gds-inline-banner__summary gds-files-collection-notice__text") {{discovering_label}}
                        }
                    }
                }
            }));
        }
    }

    None
}

fn collection_columns(ctx: &Context) -> Option<Vec<(&'static str, f32)>> {
    let table = ctx.read_structure(|state| {
        let tab = state.tab();
        CollectionTable::for_tab(&tab.contents, &tab.rows)
    })?;
    let viewport = Geometry(ctx).table_viewport_width().max(240.0);
    let compact = Geometry(ctx).narrow_collection();
    Some(table.columns(viewport, compact))
}

fn collection_header(ctx: &Context) -> Option<AnyView> {
    install_surfaces_stylesheet();
    let columns = Collections(ctx).collection_column_ids()?;
    let sortable = Rows(ctx).sortable_columns();
    let sort = ctx.read(|state| state.tab().sort);

    let cells: Vec<AnyView> = columns
        .iter()
        .copied()
        .enumerate()
        .map(|(idx, label_id)| {
            let is_name_col = idx == 0;
            let is_right_aligned = label_id == "size" || label_id == "archive-compressed-size";
            let label = i18n::text(label_id);
            let column = Column::from_id(label_id).filter(|col| sortable.contains(col));
            let col_class = collection_column_class(idx);

            if let Some(col) = column {
                let active = sort.key == col;
                let ascending = sort.direction == Direction::Ascending;
                let c = ctx.clone();
                let a11y_label = SharedString::from(label.clone());
                let sort_state = if active {
                    HeaderSortState::Active { ascending }
                } else {
                    HeaderSortState::Inactive
                };
                let content = column_header_content(
                    label,
                    "gds-files-collection-header__label",
                    "gds-files-collection-header__sort",
                    sort_state,
                    is_right_aligned,
                );
                AnyView::new(view! {
                    row(
                        class = format!("gds-files-collection-header__cell {col_class}"),
                    ) {
                        control(
                            class = "gds-files-collection-header__button",
                            attr:data-name-col = is_name_col.then(|| "true".to_owned()),
                            attr:data-align = is_right_aligned.then(|| "end".to_owned()),
                            attr:data-active = active.then(|| "true".to_owned()),
                            tabindex = Focus::Sequential,
                            a11y:role = Role::Button,
                            a11y:label = a11y_label,
                            on:click = move |_| Dispatch(&c).column_sort(col),
                        ) {
                            {content}
                        }
                    }
                })
            } else {
                AnyView::new(view! {
                    row(
                        class = format!("gds-files-collection-header__cell {col_class}"),
                    ) {
                        row(
                            class = "gds-files-collection-header__static",
                            attr:data-name-col = is_name_col.then(|| "true".to_owned()),
                            attr:data-align = is_right_aligned.then(|| "end".to_owned()),
                        ) {
                            text(class = "gds-files-collection-header__label") {{label}}
                        }
                    }
                })
            }
        })
        .collect();

    Some(AnyView::new(view! {
        row(class = "gds-files-collection-header") {
            {cells}
        }
    }))
}

fn collection_cells(
    ctx: &Context,
    row: &Row,
    index: usize,
    selected: Binding<bool>,
    is_cut: Signal<bool, LocalStorage>,
    description: Option<&str>,
) -> Option<Vec<AnyView>> {
    install_surfaces_stylesheet();
    let col_count = Collections(ctx).collection_column_ids()?.len();
    let sel_bool = Signal::derive_local(move || selected.get().unwrap_or(false));
    let name_row = CollectionNameRow {
        ctx,
        index,
        selected: sel_bool,
        is_cut,
        description,
    };

    match row {
        Row::File(entry) => {
            let icon = FileIcon::for_entry(entry);
            let artwork = collection_artwork(
                icon.base(),
                Inspection(ctx).row_icon_candidates(row),
                icon.badge(),
                FileIcon::is_directory(entry),
                sel_bool,
            );
            let address = entry.path.display().to_string();
            let name_cell = name_cell_view(
                artwork,
                entry.label().to_owned(),
                Some(address.clone()),
                &name_row,
                collection_column_class(0),
            );
            Some(vec![
                name_cell,
                timestamp_cell(entry.modified, 1),
                meta_text_cell(EntryPresentation::type_label(entry), false, false, None, 2),
                meta_text_cell(EntryPresentation::size_label(entry), true, false, None, 3),
                meta_text_cell(address.clone(), false, false, Some(address), 4),
            ])
        }
        Row::Place(location) => {
            let rows = Rows(ctx);
            let entry = rows.place_entry(location);
            let address = location.display_address();
            let (name, artwork, modified, kind_label, size_label) = match &entry {
                Some(entry) => {
                    let icon = FileIcon::for_entry(entry);
                    let label = if matches!(
                        location,
                        Location::Volume { relative, .. } if relative.is_empty()
                    ) {
                        rows.location_title(location)
                    } else if entry.display_name.is_empty() {
                        location.label()
                    } else {
                        entry.label().to_owned()
                    };
                    let art = collection_artwork(
                        icon.base(),
                        FileIcon::candidates_for_entry(entry),
                        icon.badge(),
                        FileIcon::is_directory(entry),
                        sel_bool,
                    );
                    (
                        label,
                        art,
                        entry.modified,
                        EntryPresentation::type_label(entry),
                        EntryPresentation::size_label(entry),
                    )
                }
                None => {
                    let is_dir =
                        matches!(location, Location::Directory(_) | Location::Volume { .. });
                    let art = collection_artwork(
                        location.icon(),
                        Inspection(ctx).row_icon_candidates(row),
                        None,
                        is_dir,
                        sel_bool,
                    );
                    let label = rows.location_title(location);
                    (
                        label,
                        art,
                        None,
                        fallback_place_type_label(location),
                        UNKNOWN_VALUE.to_owned(),
                    )
                }
            };

            let name_cell = name_cell_view(
                artwork,
                name,
                Some(address.clone()),
                &name_row,
                collection_column_class(0),
            );
            Some(vec![
                name_cell,
                timestamp_cell(modified, 1),
                meta_text_cell(kind_label, false, false, None, 2),
                meta_text_cell(size_label, true, false, None, 3),
                meta_text_cell(address.clone(), false, false, Some(address), 4),
            ])
        }
        Row::Trash(entry) => {
            let (base, badge, is_dir) = trash_entry_artwork(entry);
            let artwork = collection_artwork(
                base,
                Inspection(ctx).row_icon_candidates(row),
                badge,
                is_dir,
                sel_bool,
            );
            let name = entry.name.to_string_lossy().into_owned();
            let name_cell = name_cell_view(
                artwork,
                name.clone(),
                Some(wrap_tokens(&name)),
                &name_row,
                collection_column_class(0),
            );

            let full_original = entry.original_path.display().to_string();
            let size_label = if let Some(items) = entry.items {
                i18n::count("item-count", items)
            } else if let Some(bytes) = entry.size {
                EntryPresentation::format_size(bytes)
            } else {
                UNKNOWN_VALUE.to_owned()
            };

            Some(vec![
                name_cell,
                meta_text_cell(full_original.clone(), false, false, Some(full_original), 1),
                timestamp_cell(entry.deleted_at, 2),
                meta_text_cell(size_label, true, false, None, 3),
            ])
        }
        Row::Tag(tag) => {
            let artwork = collection_artwork(
                IconName::Tag,
                Inspection(ctx).row_icon_candidates(row),
                None,
                false,
                sel_bool,
            );
            let leaf = row.label();
            let tip = if tag.contains('/') {
                tag.clone()
            } else {
                wrap_tokens(&leaf)
            };
            let name_cell = name_cell_view(
                artwork,
                leaf,
                Some(tip),
                &name_row,
                collection_column_class(0),
            );

            if col_count <= 1 {
                Some(vec![name_cell])
            } else {
                let tag_address = TagAddress::new(tag).map_or_else(
                    |_| format!("tag://{tag}"),
                    |addr| Location::Tags(addr).display_address(),
                );
                Some(vec![
                    name_cell,
                    timestamp_cell(None, 1),
                    meta_text_cell(i18n::text("tags-title"), false, false, None, 2),
                    meta_text_cell(UNKNOWN_VALUE.to_owned(), true, false, None, 3),
                    meta_text_cell(tag_address.clone(), false, false, Some(tag_address), 4),
                ])
            }
        }
        Row::Remote(entry) => {
            let view = entry.as_virtual_entry();
            let (base, badge, is_dir) = virtual_entry_artwork(view);
            let artwork = collection_artwork(
                base,
                Inspection(ctx).row_icon_candidates(row),
                badge,
                is_dir,
                sel_bool,
            );
            let name_cell = name_cell_view(
                artwork,
                entry.name.clone(),
                Some(wrap_tokens(&entry.name)),
                &name_row,
                collection_column_class(0),
            );

            let size_text = if entry.kind == remote::EntryKind::Directory {
                UNKNOWN_VALUE.to_owned()
            } else {
                entry
                    .size
                    .map_or_else(|| UNKNOWN_VALUE.to_owned(), EntryPresentation::format_size)
            };

            Some(vec![
                name_cell,
                timestamp_cell(entry.modified, 1),
                meta_text_cell(virtual_entry_type_label(view), false, false, None, 2),
                meta_text_cell(size_text, true, false, None, 3),
            ])
        }
        Row::Archive(entry) => {
            let view = entry.as_virtual_entry();
            let (base, badge, is_dir) = virtual_entry_artwork(view);
            let badge = if entry.meta.encrypted {
                Some(IconName::Lock)
            } else {
                badge
            };
            let artwork = collection_artwork(
                base,
                Inspection(ctx).row_icon_candidates(row),
                badge,
                is_dir,
                sel_bool,
            );
            let name_cell = name_cell_view(
                artwork,
                entry.meta.name.clone(),
                Some(wrap_tokens(&entry.meta.name)),
                &name_row,
                collection_column_class(0),
            );
            let is_archive_dir = entry.meta.kind == gds::service::archive::EntryKind::Directory;
            let size_text = if is_archive_dir {
                UNKNOWN_VALUE.to_owned()
            } else {
                entry
                    .meta
                    .size
                    .map_or_else(|| UNKNOWN_VALUE.to_owned(), EntryPresentation::format_size)
            };
            let compressed_text = if is_archive_dir {
                UNKNOWN_VALUE.to_owned()
            } else {
                entry
                    .meta
                    .compressed_size
                    .map_or_else(|| UNKNOWN_VALUE.to_owned(), EntryPresentation::format_size)
            };

            Some(vec![
                name_cell,
                timestamp_cell(entry.meta.modified, 1),
                meta_text_cell(virtual_entry_type_label(view), false, false, None, 2),
                meta_text_cell(size_text, true, false, None, 3),
                meta_text_cell(compressed_text, true, false, None, 4),
            ])
        }
        Row::Volume(volume) => {
            let snapshot = ctx.services().volumes.snapshot_untracked();
            let base_icon = volume_device_icon(volume, &snapshot);
            let artwork = collection_artwork(
                base_icon,
                Inspection(ctx).row_icon_candidates(row),
                None,
                false,
                sel_bool,
            );
            let name_label = collection_name_label(volume.name.clone(), &name_row);
            let busy = DeviceOps(ctx).device_is_busy(&volume.id);
            let busy_spinner = busy.then(|| {
                view! {
                    Spinner(label = volume.name.clone())
                }
                .into_view()
            });
            let system_badge = volume.system_mount.then(|| {
                view! {
                    text(class = "gds-files-collection-cell__badge") {{i18n::text("device-system-volume")}}
                }
                .into_view()
            });

            let name_cell = AnyView::new(view! {
                row(
                    class = format!("gds-files-collection-cell {}", collection_column_class(0)),
                ) {
                    {artwork}
                    {name_label}
                    {busy_spinner}
                    {system_badge}
                }
            });

            let (format_text, format_emphasis) = if volume.filesystem.is_empty() {
                (UNKNOWN_VALUE.to_owned(), false)
            } else {
                (volume.filesystem.clone(), true)
            };

            Some(vec![
                name_cell,
                meta_text_cell(format_text, false, format_emphasis, None, 1),
                volume_capacity_cell(ctx, volume, sel_bool, 2),
                volume_mount_point_cell(ctx, volume, 3),
            ])
        }
    }
}

/// Layer 6 accessor for collection tables, headers, cells, notices, and the network page.
pub(in crate::pages::workspace) struct Collections<'a>(pub &'a Context);

impl Collections<'_> {
    pub(super) fn install_surfaces_stylesheet() {
        install_surfaces_stylesheet();
    }

    pub(super) fn network_content(&self) -> AnyView {
        network::network_content(self.0)
    }

    pub(super) fn collection_notice(&self) -> Option<AnyView> {
        collection_notice(self.0)
    }

    pub(super) fn collection_body_state(&self) -> Option<CollectionBodyState> {
        CollectionBodyState::for_context(self.0)
    }

    pub(super) fn collection_empty_label(&self) -> Option<&'static str> {
        let filtered = !self.0.inputs().filter.with(String::is_empty);
        self.0.read(|state| {
            let tab = state.tab();
            if !tab.rows.is_empty() || tab.is_recursive_search_active() {
                return None;
            }
            if filtered {
                return Some("empty-filter");
            }
            match &tab.contents {
                Contents::Places(_) | Contents::Recent(_) | Contents::Tags { .. } => {
                    Some("empty-collection")
                }
                Contents::Trash(_) => Some("recycle-empty"),
                Contents::Remote { .. } | Contents::Archive { .. } => Some("empty-directory"),
                Contents::Volumes => Some("device-none"),
                Contents::Network { .. } => Some("network-empty"),
                Contents::Directory
                | Contents::EmptyRemote
                | Contents::EmptyArchive
                | Contents::Unavailable(_) => None,
            }
        })
    }

    pub(super) fn collection_column_ids(&self) -> Option<&'static [&'static str]> {
        self.0.read_structure(|state| {
            let tab = state.tab();
            CollectionTable::for_tab(&tab.contents, &tab.rows).map(CollectionTable::column_ids)
        })
    }

    pub(super) fn collection_columns(&self) -> Option<Vec<(&'static str, f32)>> {
        collection_columns(self.0)
    }

    pub(super) fn collection_header(&self) -> Option<AnyView> {
        collection_header(self.0)
    }

    pub(super) fn collection_cells(
        &self,
        row: &Row,
        index: usize,
        selected: Binding<bool>,
        is_cut: Signal<bool, LocalStorage>,
        description: Option<&str>,
    ) -> Option<Vec<AnyView>> {
        collection_cells(self.0, row, index, selected, is_cut, description)
    }
}
