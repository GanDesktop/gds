//! Virtualized file list/table view, column headers, column resize drag, and shared row state.

use std::{cell::Cell, rc::Rc};

use gds::app::Gds;
use gds::appearance::motion::{WORKSPACE_DURATION_MS, use_transition};
use gds::i18n;
use gds::ui::feedback::tooltip::{HintTooltipProps, wrap_tokens};
use gds::ui::list::ListSurfaceProps;
use gds::ui::page::{PageTableAreaProps, TABLE_INSET};
use gds::ui::time::TimestampViewProps;
use gds::ui::{IconName, IconProps};
use zgui::geom::{CssPx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    RenderEffect, RwSignal, Signal, UnsyncCallback, enter_non_reactive_zone, on_cleanup_local,
};
use zgui::view::{CustomPropertyName, Scoped, current_host, events, install_stylesheet};
use zgui::vocab::{Key, Modifiers, NamedKey, Orientation, PointerButton, Role, SharedString};
use zgui::{include_css, view};
use zgui_ui::VirtualListProps;
use zgui_ui_primitives::Binding;

use super::super::{
    collections::{
        COLLECTION_MAX_COLUMNS, Collections, HeaderSortState, collection_column_class,
        column_header_content,
    },
    keyboard::Keyboard,
};
use crate::{
    entities::file::{columns::Column, sorting::Direction, ui::EntryPresentation},
    pages::workspace::{
        navigation::{EnrichmentRunner, Navigator},
        operations::{Dispatch, LocalOps},
        panes::{DragHost, Inspection, Marquee, MenuHost, marquee},
        projection::{Geometry, Rows},
        state::{
            context::{Context, local_memo},
            model::{Row, RowKey, SearchTreeRowMeta},
        },
    },
};

const NAME_MIN_WIDTH: f32 = 180.0;
const NAME_DEFAULT_MAX_WIDTH: f32 = 500.0;
const NAME_WIDTH_FRACTION: f32 = 0.45;
const LIST_SHEET: &str = "gds-files-workspace-list";

const LIST_CSS: &str = include_css!("list.css");

pub(super) fn install_list_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(LIST_SHEET, LIST_CSS);
    }
}

const MAX_COLUMN_WIDTH: f32 = 900.0;
const COLUMN_KEY_STEP: f32 = 16.0;
const COLUMN_KEY_LARGE_STEP: f32 = 48.0;

#[derive(Clone, PartialEq)]
enum HeaderStructure {
    Hidden,
    Collection {
        columns: &'static [&'static str],
        sortable: Vec<Column>,
        sort: crate::entities::file::sorting::Sort,
        lang: Option<gds::i18n::Language>,
    },
    Directory {
        columns: crate::entities::file::columns::Layout,
        sortable: Vec<Column>,
        sort: crate::entities::file::sorting::Sort,
        lang: Option<gds::i18n::Language>,
    },
}

#[derive(Clone, Copy)]
struct ColumnWidthSpec {
    min: f32,
    default: f32,
}

const fn col_spec(min: f32, default: f32) -> ColumnWidthSpec {
    ColumnWidthSpec { min, default }
}

pub(super) struct PreparedRow {
    pub(super) row: Row,
    columns: crate::entities::file::columns::Layout,
    pub(super) hidden: bool,
    pub(super) key: RowKey,
    pub(super) selected_sig: Signal<bool, LocalStorage>,
    pub(super) cursor_sig: Signal<bool, LocalStorage>,
    pub(super) selection_progress: Signal<f32, LocalStorage>,
    pub(super) label: String,
    pub(super) relative_parent: Option<String>,
    pub(super) tree_row: Option<SearchTreeRowMeta>,
    pub(super) tree_tooltip_path: Option<String>,
    pub(super) narrow_tree: bool,
    pub(super) a11y_description: Option<String>,
    pub(super) desc_attrs: Attrs,
    pub(super) is_cut: Signal<bool, LocalStorage>,
    pub(super) ghosted: Signal<bool, LocalStorage>,
}

fn in_search_tree(ctx: &Context) -> bool {
    ctx.read_structure(|state| state.tab().is_search_tree_active())
}

fn narrow_search_tree(ctx: &Context) -> bool {
    in_search_tree(ctx) && Geometry(ctx).narrow_collection()
}

const fn column_width_class(column: Column) -> &'static str {
    match column {
        Column::Name => "gds-files-col-name",
        Column::Modified => "gds-files-col-modified",
        Column::Accessed => "gds-files-col-accessed",
        Column::Type => "gds-files-col-type",
        Column::Size => "gds-files-col-size",
        Column::Owner => "gds-files-col-owner",
        Column::Group => "gds-files-col-group",
        Column::DetailedType => "gds-files-col-detailed-type",
        Column::Permissions => "gds-files-col-permissions",
    }
}

fn table_column_attrs(ctx: &Context) -> Attrs {
    let mut attrs = Attrs::new();
    for column in Column::ALL {
        let ctx = ctx.clone();
        let width = local_memo(move || column_width(&ctx, column));
        attrs = attrs.custom_property(
            CustomPropertyName::new(column_width_class(column)),
            move || Some(format!("{:.2}px", width.get())),
        );
    }
    let collection_ctx = ctx.clone();
    let collection_columns = local_memo(move || Collections(&collection_ctx).collection_columns());
    for index in 0..COLLECTION_MAX_COLUMNS {
        let width = local_memo(move || {
            collection_columns.with(|cols| {
                cols.as_ref()
                    .and_then(|items| items.get(index).map(|(_, w)| *w))
            })
        });
        attrs = attrs.custom_property(
            CustomPropertyName::new(collection_column_class(index)),
            move || width.get().map(|w| format!("{w:.2}px")),
        );
    }
    attrs
}

const fn column_width_spec(column: Column) -> ColumnWidthSpec {
    match column {
        Column::Name => col_spec(NAME_MIN_WIDTH, NAME_DEFAULT_MAX_WIDTH),
        Column::Modified | Column::Accessed => col_spec(144.0, 160.0),
        Column::Type => col_spec(96.0, 110.0),
        Column::Size => col_spec(88.0, 100.0),
        Column::Owner | Column::Group | Column::DetailedType => col_spec(90.0, 130.0),
        Column::Permissions => col_spec(84.0, 96.0),
    }
}

const fn column_min_width(column: Column) -> f32 {
    column_width_spec(column).min
}

fn table_viewport_width_untracked(ctx: &Context) -> f32 {
    (ctx.chrome().content_width.get_untracked() - TABLE_INSET * 2.0)
        .floor()
        .max(1.0)
}

fn resolve_column_width(column: Column, explicit: Option<f32>, viewport_width: f32) -> f32 {
    let spec = column_width_spec(column);
    if let Some(width) = explicit {
        return width.max(spec.min);
    }
    let fallback = if column == Column::Name {
        (viewport_width * NAME_WIDTH_FRACTION).clamp(NAME_MIN_WIDTH, NAME_DEFAULT_MAX_WIDTH)
    } else {
        spec.default
    };
    fallback.max(spec.min)
}

pub(super) fn column_width(ctx: &Context, column: Column) -> f32 {
    let explicit = ctx
        .chrome()
        .column_widths
        .with(|widths| widths.get(&column).copied());
    let viewport = if explicit.is_none() && column == Column::Name {
        Geometry(ctx).table_viewport_width()
    } else {
        0.0
    };
    resolve_column_width(column, explicit, viewport)
}

pub(super) fn column_width_untracked(ctx: &Context, column: Column) -> f32 {
    let explicit = ctx
        .chrome()
        .column_widths
        .with_untracked(|widths| widths.get(&column).copied());
    let viewport = if explicit.is_none() && column == Column::Name {
        table_viewport_width_untracked(ctx)
    } else {
        0.0
    };
    resolve_column_width(column, explicit, viewport)
}

fn content_columns_width(ctx: &Context) -> f32 {
    if narrow_search_tree(ctx) {
        return Geometry(ctx).table_viewport_width();
    }
    if let Some(columns) = Collections(ctx).collection_columns() {
        return columns.into_iter().map(|(_, width)| width).sum::<f32>();
    }
    ctx.read(|state| {
        state
            .tab()
            .columns
            .columns()
            .iter()
            .map(|column| column_width(ctx, *column))
            .sum::<f32>()
    })
}

fn table_width(ctx: &Context) -> f32 {
    content_columns_width(ctx).max(Geometry(ctx).table_viewport_width())
}

fn persist_column_widths(ctx: &Context) {
    let widths = ctx
        .chrome()
        .column_widths
        .get_untracked()
        .into_iter()
        .map(|(col, width)| (col.id().to_owned(), width))
        .collect();
    ctx.update(|state| {
        state
            .places
            .set_widths(state.tab().navigation.location().clone(), widths);
    });
    ctx.save_places();
}

fn pointer_inside_node(node: NodeRef, x: f32, y: f32) -> Option<bool> {
    let bounds = gds::ui::support::node_css_bounds(&node)?;
    let left = bounds.origin.x.0;
    let top = bounds.origin.y.0;
    let right = left + bounds.size.width.0;
    let bottom = top + bounds.size.height.0;
    Some(x >= left && x <= right && y >= top && y <= bottom)
}

fn column_header(ctx: &Context, column: Column) -> AnyView {
    let sort_ctx = ctx.clone();
    let resize_drag = ctx.clone();
    let resize_cancel = ctx.clone();
    let resize_end = ctx.clone();
    let sortable = Rows(ctx).sortable_columns_untracked().contains(&column);
    let sorting = ctx.read_untracked(|state| {
        let tab = state.tab();
        tab.active_search()
            .filter(|session| session.has_active_query())
            .map(|session| session.custom_sort.unwrap_or_default())
            .unwrap_or(tab.sort)
    });
    let active = sortable && sorting.key == column;
    let ascending = sorting.direction == Direction::Ascending;
    let align_end = column == Column::Size;

    let drag_state: RwSignal<Option<(f32, f32)>, LocalStorage> = RwSignal::new_local(None);
    let hovered = Rc::new(Cell::new(false));
    let header_cell_ref = NodeRef::new();
    let resize_ref = NodeRef::new();
    #[cfg(test)]
    {
        super::tests::record_header_cell_node(column, header_cell_ref);
        super::tests::record_header_resize_node(column, resize_ref);
    }
    let window = try_use_window();
    {
        let cleanup_win = window.clone();
        let cleanup_hovered = Rc::clone(&hovered);
        on_cleanup_local(move || {
            if (drag_state.try_get_untracked().flatten().is_some() || cleanup_hovered.get())
                && let Some(ref w) = cleanup_win
            {
                w.set_cursor(CursorStyle::Default);
            }
        });
    }

    let label_text = i18n::text(column.label_id());
    let min_width = column_min_width(column);
    let splitter_width = local_memo({
        let ctx = ctx.clone();
        move || column_width(&ctx, column)
    });
    let splitter_label = label_text.clone();
    let splitter_attrs = Attrs::new().a11y_from(
        A11yBinding::new(Role::Splitter)
            .orientation(Orientation::Vertical)
            .label(move || SharedString::from(splitter_label.clone()))
            .numeric_value(move || f64::from(splitter_width.get()))
            .step(move |a11y| {
                a11y.numeric_range(f64::from(min_width), f64::from(MAX_COLUMN_WIDTH))
                    .numeric_step(f64::from(COLUMN_KEY_STEP))
            }),
    );
    let sort_state = if !sortable {
        HeaderSortState::Unsortable
    } else if active {
        HeaderSortState::Active { ascending }
    } else {
        HeaderSortState::Inactive
    };
    let content = column_header_content(
        label_text.clone(),
        "gds-files-header-label",
        "gds-files-header-sort",
        sort_state,
        align_end,
    );

    AnyView::new(view! {
        row(
            node_ref = header_cell_ref,
            class = format!("gds-files-header-cell {}", column_width_class(column))
        ) {
            control(
                class = "gds-files-header-button",
                attr:data-name-col = (column == Column::Name).then(|| "true".to_owned()),
                attr:data-align-end = align_end.then(|| "true".to_owned()),
                attr:data-sortable = if sortable { "true" } else { "false" },
                attr:data-active = active.then(|| "true".to_owned()),
                tabindex = if sortable { Focus::Sequential } else { Focus::Programmatic },
                a11y:role = Role::Button,
                a11y:label = SharedString::from(label_text),
                a11y:disabled = !sortable,
                on:click = move |_| {
                    if sortable {
                        Dispatch(&sort_ctx).column_sort(column);
                    }
                }
            ) {
                {content}
            }
            box(
                node_ref = resize_ref,
                class = "gds-files-header-resize",
                tabindex = Focus::Sequential,
                {..splitter_attrs},
                on:key_down = {
                    let c = ctx.clone();
                    move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if ev.modifiers.contains(Modifiers::CONTROL)
                            || ev.modifiers.contains(Modifiers::ALT)
                            || ev.modifiers.contains(Modifiers::META)
                        {
                            return;
                        }
                        let step = if ev.modifiers.contains(Modifiers::SHIFT) {
                            COLUMN_KEY_LARGE_STEP
                        } else {
                            COLUMN_KEY_STEP
                        };
                        let current = column_width_untracked(&c, column);
                        let next = match ev.key {
                            Key::Named(NamedKey::ArrowLeft) => {
                                (current - step).clamp(min_width, MAX_COLUMN_WIDTH)
                            }
                            Key::Named(NamedKey::ArrowRight) => {
                                (current + step).clamp(min_width, MAX_COLUMN_WIDTH)
                            }
                            Key::Named(NamedKey::Home) if !ev.modifiers.contains(Modifiers::SHIFT) => {
                                min_width
                            }
                            Key::Named(NamedKey::End) if !ev.modifiers.contains(Modifiers::SHIFT) => {
                                MAX_COLUMN_WIDTH
                            }
                            _ => return,
                        };
                        ev.prevent_default();
                        ev.stop_propagation();
                        if (next - current).abs() > f32::EPSILON {
                            c.chrome().column_widths.update(|widths| {
                                widths.insert(column, next);
                            });
                            persist_column_widths(&c);
                        }
                    }
                },
                on:pointer_down = {
                    let win = window.clone();
                    move |ev: &mut EventCx<'_, events::PointerDown>| {
                        if ev.button != Some(PointerButton::Primary) || !ev.primary {
                            return;
                        }
                        let w = column_width_untracked(&resize_drag, column);
                        drag_state.set(Some((ev.position.x.0, w)));
                        if let Some(ref win) = win {
                            win.set_cursor(CursorStyle::ResizeEastWest);
                        }
                        ev.capture_pointer();
                        ev.stop_propagation();
                    }
                },
                on:pointer_move = {
                    let c = ctx.clone();
                    move |ev: &mut EventCx<'_, events::PointerMove>| {
                        let Some((start_x, base_w)) = drag_state.get_untracked() else {
                            return;
                        };
                        let delta = ev.position.x.0 - start_x;
                        c.chrome().column_widths.update(|widths| {
                            widths.insert(
                                column,
                                (base_w + delta).clamp(min_width, MAX_COLUMN_WIDTH),
                            );
                        });
                    }
                },
                on:pointer_up = {
                    let win = window.clone();
                    let hovered = Rc::clone(&hovered);
                    move |ev: &mut EventCx<'_, events::PointerUp>| {
                        if drag_state.get_untracked().is_some() {
                            drag_state.set(None);
                            ev.release_pointer();
                            let inside = pointer_inside_node(
                                resize_ref,
                                ev.position.x.0,
                                ev.position.y.0,
                            )
                            .unwrap_or_else(|| hovered.get());
                            hovered.set(inside);
                            if !inside
                                && let Some(ref w) = win
                            {
                                w.set_cursor(CursorStyle::Default);
                            }
                            persist_column_widths(&resize_end);
                        }
                    }
                },
                on:pointer_cancel = {
                    let win = window.clone();
                    let hovered = Rc::clone(&hovered);
                    move |ev: &mut EventCx<'_, events::PointerCancel>| {
                        if let Some((_, original)) = drag_state.get_untracked() {
                            drag_state.set(None);
                            ev.release_pointer();
                            hovered.set(false);
                            if let Some(ref w) = win {
                                w.set_cursor(CursorStyle::Default);
                            }
                            resize_cancel.chrome().column_widths.update(|widths| {
                                widths.insert(column, original);
                            });
                        }
                    }
                },
                on:pointer_enter = {
                    let win = window.clone();
                    let hovered = Rc::clone(&hovered);
                    move |_| {
                        hovered.set(true);
                        if let Some(ref w) = win {
                            w.set_cursor(CursorStyle::ResizeEastWest);
                        }
                    }
                },
                on:pointer_leave = {
                    let win = window;
                    move |_| {
                        hovered.set(false);
                        if drag_state.get_untracked().is_none()
                            && let Some(ref w) = win
                        {
                            w.set_cursor(CursorStyle::Default);
                        }
                    }
                }
            )
        }
    })
}

pub(super) fn attach_list_scroll_observer(ctx: &Context) {
    let list_node = ctx.focus().list;
    let scroll_obs = list_node.observe_scroll();
    let ctx = ctx.clone();
    let scroll_fx = RenderEffect::new(move |_| {
        let pos = scroll_obs.get();
        if pos.scrollport.width.0 > 0.0 || pos.scrollport.height.0 > 0.0 {
            let s = gds::ui::support::node_scale(&list_node);
            EnrichmentRunner(&ctx).viewport_changed(Point::new(
                CssPx(pos.offset.x.0 / s),
                CssPx(pos.offset.y.0 / s),
            ));
        }
    });
    on_cleanup_local(move || drop(scroll_fx));
}

pub(super) fn clear_blank_selection(ctx: &Context) {
    ctx.reset_typeahead();
    ctx.update_selection(|state| {
        let view = state.tab_mut().navigation.view_mut();
        view.selection.clear();
        view.anchor = None;
    });
}

pub(super) fn list_view(ctx: &Context) -> AnyView {
    let ctx = ctx.clone();
    AnyView::new(Scoped::new(move || list_view_scoped(&ctx)))
}

fn list_view_scoped(ctx: &Context) -> AnyView {
    attach_list_scroll_observer(ctx);

    let list_node = ctx.focus().list;
    let viewport = NodeRef::new();
    let count_ctx = ctx.clone();
    let rows_ctx = ctx.clone();
    let header_ctx = ctx.clone();
    let table_ctx = ctx.clone();
    let overflow_ctx = ctx.clone();

    let row_h_ctx = ctx.clone();
    let hdr_h_ctx = ctx.clone();
    let row_height_sig = Signal::derive_local(move || Geometry(&row_h_ctx).list_row_height());
    let row_count =
        Signal::derive_local(move || count_ctx.read_structure(|state| state.tab().rows.len()));
    let header_h_sig = Signal::derive_local(move || {
        if row_count.get() == 0 || narrow_search_tree(&hdr_h_ctx) {
            0.0
        } else {
            Geometry(&hdr_h_ctx).list_header_height()
        }
    });
    let empty = local_memo({
        let ctx = ctx.clone();
        move || Collections(&ctx).collection_empty_label()
    });
    let header_structure = local_memo({
        let ctx = ctx.clone();
        move || {
            if narrow_search_tree(&ctx) {
                return HeaderStructure::Hidden;
            }
            let lang = Gds::try_current().map(|gds| gds.i18n().language());
            let sortable = Rows(&ctx).sortable_columns_untracked();
            if let Some(columns) = Collections(&ctx).collection_column_ids() {
                let sort = ctx.read_structure(|state| state.tab().sort);
                HeaderStructure::Collection {
                    columns,
                    sortable,
                    sort,
                    lang,
                }
            } else {
                let (columns, sort) = ctx.read_structure(|state| {
                    let tab = state.tab();
                    let sort = tab
                        .active_search()
                        .filter(|session| session.has_active_query())
                        .map(|session| session.custom_sort.unwrap_or_default())
                        .unwrap_or(tab.sort);
                    (tab.columns.clone(), sort)
                });
                HeaderStructure::Directory {
                    columns,
                    sortable,
                    sort,
                    lang,
                }
            }
        }
    });

    let has_marquee = ctx.read_untracked(|state| state.picker.is_none() && state.allows_multiple());
    let blank_press = (!has_marquee).then(|| {
        let clear_ctx = ctx.clone();
        UnsyncCallback::new(move |()| clear_blank_selection(&clear_ctx))
    });

    let focus_visible = ctx.focus().list_focus_visible;
    let table_col_attrs = table_column_attrs(ctx);
    let target = AnyView::new(view! {
        ListSurface(
            scroll_ref = list_node,
            rows = row_count,
            row_height = row_height_sig,
            header_height = header_h_sig,
            inset_x = TABLE_INSET,
            on_blank_press = blank_press,
            class = "gds-files-list-surface"
        ) {
            PageTableArea(class = "gds-files-table-area", {..table_col_attrs}) {
                scroll(
                    node_ref = viewport,
                    class = "gds-files-table-x",
                    attr:data-focus-visible = move || {
                        focus_visible.get().then(|| "true".to_owned())
                    },
                    attr:data-scroll-x = move || {
                        (content_columns_width(&overflow_ctx)
                            > Geometry(&overflow_ctx).table_viewport_width() + 0.5)
                            .then(|| "true".to_owned())
                    }
                ) {
                    column(
                        class = "gds-files-table-inner",
                        style:min-width = move || Some(format!("{:.2}px", table_width(&table_ctx)))
                    ) {
                        {{move || {
                            let structure = header_structure.get();
                            let _z = enter_non_reactive_zone();
                            match structure {
                                HeaderStructure::Hidden => AnyView::new(()),
                                HeaderStructure::Collection { .. } => {
                                    Collections(&header_ctx)
                                        .collection_header()
                                        .unwrap_or_else(|| AnyView::new(()))
                                }
                                HeaderStructure::Directory { columns, .. } => {
                                    let cells = columns
                                        .columns()
                                        .iter()
                                        .map(|column| column_header(&header_ctx, *column))
                                        .collect::<Vec<_>>();
                                    AnyView::new(view! {
                                        row(class = "gds-files-header-row") {{cells}}
                                    })
                                }
                            }
                        }}}
                        box(class = "gds-files-list-host") {
                            VirtualList(
                                node_ref = Some(list_node),
                                count = row_count,
                                row_size = row_height_sig,
                                label = i18n::text("app-title"),
                                class = "gds-files-virtual-list",
                                row = move |index: usize| visible_list_row(&rows_ctx, index)
                            ) {}
                            {{move || empty.get().map(|label| AnyView::new(view! {
                                box(class = "gds-files-empty-overlay") {
                                    text {{i18n::text(label)}}
                                }
                            }))}}
                        }
                    }
                }
            }
        }
    });

    let dropped = DragHost(ctx).background_drop_target(target);
    let surface = if has_marquee {
        Marquee(ctx).marquee_surface(dropped, marquee::Layout::List { viewport })
    } else {
        dropped
    };
    MenuHost(ctx).directory_menu(surface)
}

pub(super) fn visible_row_slot(
    ctx: &Context,
    index: usize,
    is_grid: bool,
    render: impl Fn(&Context, usize) -> AnyView + 'static,
) -> AnyView {
    let slot_ctx = ctx.clone();
    let row_key = local_memo(move || {
        let revision = slot_ctx.0.revision.get();
        let (tab_id, entry, columns, in_search) = {
            let state = slot_ctx.0.state.borrow();
            let tab = state.tab();
            let entry = tab.rows.get(index).map(Row::key);
            let in_search = tab.is_search_tree_active();
            (tab.id, entry, tab.columns.clone(), in_search)
        };
        let narrow_tree = !is_grid && in_search && Geometry(&slot_ctx).narrow_collection();
        (tab_id, entry, columns, narrow_tree, revision)
    });
    let render_ctx = ctx.clone();
    AnyView::new(view! {
        box(
            class = "gds-files-row-wrap",
            attr:data-grid = is_grid.then(|| "true".to_owned())
        ) {
            {{move || {
                row_key.with(|_| ());
                let _z = enter_non_reactive_zone();
                render(&render_ctx, index)
            }}}
        }
    })
}

fn visible_list_row(ctx: &Context, index: usize) -> AnyView {
    visible_row_slot(ctx, index, false, list_row_view)
}

pub(super) fn prepare_row(ctx: &Context, index: usize) -> Option<PreparedRow> {
    let (row, columns, cut_local, cut_remote, relative_parent, tree_row, tree_tooltip_path) = ctx
        .read_structure(|state| {
            let tab = state.tab();
            let Some(row) = tab.rows.get(index).cloned() else {
                return (None, tab.columns.clone(), None, None, None, None, None);
            };
            let cut_local = row.path().map(|path| path.to_owned());
            let cut_remote = match &row {
                Row::Remote(entry) => Some(entry.address.uri().to_owned()),
                _ => None,
            };
            let (relative_parent, tree_row, tree_tooltip_path) = tab
                .active_search()
                .filter(|session| session.has_active_query())
                .map_or((None, None, None), |session| {
                    let parent = row
                        .live_local_path()
                        .and_then(|path| session.relative_parent(path))
                        .filter(|parent| !parent.is_empty())
                        .map(str::to_owned);
                    let meta = session.tree_row(index).cloned();
                    let tooltip = row.live_local_path().and_then(|path| {
                        parent
                            .as_ref()
                            .map(|rel| format!("{rel}/{}", row.label()))
                            .or_else(|| {
                                path.strip_prefix(&session.root)
                                    .ok()
                                    .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                                    .filter(|rel| !rel.is_empty())
                            })
                    });
                    (parent, meta, tooltip)
                });
            (
                Some(row),
                tab.columns.clone(),
                cut_local,
                cut_remote,
                relative_parent,
                tree_row,
                tree_tooltip_path,
            )
        });
    let row = row?;
    let narrow_tree = tree_row.is_some() && Geometry(ctx).narrow_collection_untracked();
    let hidden = match &row {
        Row::File(entry) => entry.is_hidden,
        Row::Remote(entry) => entry.name.starts_with('.'),
        Row::Archive(entry) => entry.meta.name.starts_with('.'),
        Row::Place(location) => Rows(ctx)
            .place_entry(location)
            .is_some_and(|entry| entry.is_hidden),
        _ => false,
    };

    let key = row.key();
    let selected_sig = Signal::derive_local({
        let ctx = ctx.clone();
        let key = key.clone();
        move || {
            let _ = ctx.0.selection.get();
            let _ = ctx.0.revision.get();
            ctx.read_untracked(|s| s.tab().navigation.view().selection.contains(&key))
        }
    });
    let cursor_sig = Signal::derive_local({
        let ctx = ctx.clone();
        let key = key.clone();
        move || {
            if !ctx.focus().list_focus_visible.get() {
                return false;
            }
            let _ = ctx.0.selection.get();
            let _ = ctx.0.revision.get();
            ctx.read_untracked(|s| s.tab().navigation.view().cursor.as_ref() == Some(&key))
        }
    });
    let selection_goal =
        Signal::derive_local(move || if selected_sig.get() { 1.0_f32 } else { 0.0_f32 });
    let selection_progress = use_transition(selection_goal, WORKSPACE_DURATION_MS);

    let label = row.label();
    let a11y_path = row
        .path()
        .map(|path| path.display().to_string())
        .or_else(|| match &row {
            Row::Archive(entry) => Some(entry.address.display_address()),
            _ => None,
        })
        .or_else(|| cut_remote.clone());
    let desc_attrs = a11y_path.as_ref().map_or_else(Attrs::new, |path| {
        Attrs::new()
            .a11y_from(A11yBinding::unspecified().description(SharedString::from(path.clone())))
    });

    let cut_local_badge = cut_local.clone();
    let cut_remote_badge = cut_remote.clone();
    let clipboard = ctx.services().clipboard.clone();
    let is_cut = Signal::derive_local(move || {
        cut_local_badge
            .as_ref()
            .is_some_and(|path| clipboard.is_cut(path))
            || cut_remote_badge
                .as_ref()
                .is_some_and(|uri| clipboard.is_cut_uri(uri))
    });
    let drag_ctx = ctx.clone();
    let ghosted = Signal::derive_local(move || {
        cut_local.as_ref().is_some_and(|path| {
            drag_ctx.services().clipboard.is_cut(path) || drag_ctx.drag().sources.contains(path)
        }) || cut_remote
            .as_ref()
            .is_some_and(|uri| drag_ctx.services().clipboard.is_cut_uri(uri))
    });

    Some(PreparedRow {
        row,
        columns,
        hidden,
        key,
        selected_sig,
        cursor_sig,
        selection_progress,
        label,
        relative_parent,
        tree_row,
        tree_tooltip_path,
        narrow_tree,
        a11y_description: a11y_path,
        desc_attrs,
        is_cut,
        ghosted,
    })
}

fn list_row_view(ctx: &Context, index: usize) -> AnyView {
    let Some(PreparedRow {
        row,
        columns,
        hidden,
        selected_sig,
        cursor_sig,
        selection_progress,
        label,
        tree_row,
        tree_tooltip_path,
        narrow_tree,
        a11y_description,
        desc_attrs,
        is_cut,
        ghosted,
        ..
    }) = prepare_row(ctx, index)
    else {
        return AnyView::new(());
    };

    let select_ctx = ctx.clone();
    let open_ctx = ctx.clone();
    let context_ctx = ctx.clone();
    let is_tree_container = tree_row
        .as_ref()
        .is_some_and(SearchTreeRowMeta::is_container);

    // Table row (`ViewMode::List`, compact search tree, and collection tables)
    let selected_binding = Binding::controlled(selected_sig, |_| {});
    let cells: Vec<AnyView> = if let Some(collection_cells) = Collections(ctx).collection_cells(
        &row,
        index,
        selected_binding,
        is_cut,
        a11y_description.as_deref(),
    ) {
        collection_cells
    } else {
        let display_label = tree_row
            .as_ref()
            .and_then(SearchTreeRowMeta::container_label)
            .map(str::to_owned)
            .unwrap_or_else(|| label.clone());
        let label_tooltip = match &tree_tooltip_path {
            Some(path) => wrap_tokens(path),
            None => wrap_tokens(&display_label),
        };
        let a11y_value = SharedString::from(display_label.clone());
        let select_label = ctx.clone();
        let open_label = ctx.clone();
        let descendant_hits = tree_row
            .as_ref()
            .map_or(0, SearchTreeRowMeta::descendant_hits);
        let tree_count_view = (descendant_hits > 0).then(|| {
            AnyView::new(view! {
                box(class = "gds-files-tree-count") {
                    text(class = "gds-files-tree-count-text") {{descendant_hits.to_string()}}
                }
            })
        });
        let label_view = AnyView::new(view! {
            row(class = "gds-files-row-name-group") {
                text(
                    class = "gds-files-row-name-text",
                    a11y:role = Role::Label,
                    a11y:value = a11y_value,
                    a11y:selected = move || selected_sig.get(),
                    {..desc_attrs},
                    on:click = move |ev: &mut EventCx<'_, events::Click>| {
                        ev.stop_propagation();
                        Keyboard(&select_label).select_row(index, ev.modifiers);
                        select_label.focus_content();
                    },
                    on:double_click = move |ev: &mut EventCx<'_, events::DoubleClick>| {
                        ev.stop_propagation();
                        Dispatch(&open_label).open_row(index, false);
                    }
                ) {{display_label}}
                {tree_count_view}
                Show(when = move || is_cut.get()) {
                    Icon(
                        name = IconName::Scissors,
                        size = 12.0,
                        class = "gds-files-cut-icon"
                    )
                }
            }
        });

        let tree_prefix = tree_row.as_ref().map(|meta| {
            let indent_unit = if narrow_tree { 12.0 } else { 16.0 };
            let clamped_depth = meta.depth.min(if narrow_tree { 4 } else { 6 });
            let guides: Vec<AnyView> = (0..clamped_depth)
                .map(|_| {
                    AnyView::new(view! {
                        box(
                            class = "gds-files-tree-guide",
                            style:width = format!("{indent_unit:.0}px"),
                            a11y:hidden = true
                        ) {
                            box(class = "gds-files-tree-guide-line") {}
                        }
                    })
                })
                .collect();
            let toggle: AnyView = if meta.is_foldable() {
                let toggle_ctx = ctx.clone();
                let toggle_path = meta.path.clone();
                let collapsed = meta.collapsed;
                let toggle_icon = if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                let toggle_label = i18n::text(if collapsed {
                    "search-expand-dir"
                } else {
                    "search-collapse-dir"
                });
                AnyView::new(view! {
                    control(
                        class = "gds-files-tree-toggle",
                        tabindex = Focus::Programmatic,
                        a11y:role = Role::Button,
                        a11y:label = SharedString::from(toggle_label),
                        a11y:expanded = !collapsed,
                        on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                            ev.prevent_default();
                            ev.stop_propagation();
                        },
                        on:click = move |ev: &mut EventCx<'_, events::Click>| {
                            ev.stop_propagation();
                            Navigator(&toggle_ctx).toggle_search_tree_dir(&toggle_path);
                        },
                        on:double_click = |ev: &mut EventCx<'_, events::DoubleClick>| {
                            ev.stop_propagation();
                        }
                    ) {
                        Icon(name = toggle_icon, size = 12.0)
                    }
                })
            } else {
                AnyView::new(view! {
                    box(class = "gds-files-tree-toggle-spacer", a11y:hidden = true) {}
                })
            };
            AnyView::new(view! {
                row(class = "gds-files-tree-prefix") {
                    {guides}
                    {toggle}
                }
            })
        });

        let row_artwork =
            Inspection(ctx).row_artwork_with_selection(&row, 18.0, selection_progress);
        let artwork_view = AnyView::new(view! {
            box(class = "gds-files-tree-artwork") {
                {row_artwork}
            }
        });
        let name_cell_ref = NodeRef::new();
        #[cfg(test)]
        super::tests::record_row_cell_node(index, Column::Name, name_cell_ref);
        let name_col_class = if narrow_tree {
            "gds-files-name-cell-fill"
        } else {
            column_width_class(Column::Name)
        };
        let is_tree_row = tree_row.is_some();
        let mut name = Some(AnyView::new(view! {
            HintTooltip(
                text = label_tooltip,
                trigger_class = name_col_class,
            ) {
                row(
                    node_ref = name_cell_ref,
                    class = format!("gds-files-name-cell {name_col_class}"),
                    attr:data-tree-row = is_tree_row.then(|| "true".to_owned()),
                    attr:data-narrow-tree = narrow_tree.then(|| "true".to_owned()),
                ) {
                    {tree_prefix}
                    {artwork_view}
                    {label_view}
                }
            }
        }));
        if narrow_tree {
            vec![name.take().unwrap_or_else(|| AnyView::new(()))]
        } else {
            columns
                .columns()
                .iter()
                .map(|column| {
                    if *column == Column::Name {
                        name.take().unwrap_or_else(|| AnyView::new(()))
                    } else {
                        cell(index, &row, *column, is_tree_container)
                    }
                })
                .collect()
        }
    };

    let target = AnyView::new(view! {
        row(
            class = "gds-files-row-content",
            attr:data-selected = move || selected_sig.get().then(|| "true".to_owned()),
            attr:data-cursor = move || cursor_sig.get().then(|| "true".to_owned()),
            attr:data-ghosted = move || ghosted.get().then(|| "true".to_owned()),
            attr:data-hidden-entry = hidden.then(|| "true".to_owned()),
            attr:data-tree-container = is_tree_container.then(|| "true".to_owned()),
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                Keyboard(&select_ctx).select_row(index, ev.modifiers);
                select_ctx.focus_content();
            },
            on:double_click = move |_: &mut EventCx<'_, events::DoubleClick>| {
                Dispatch(&open_ctx).open_row(index, false);
            },
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Secondary) {
                    LocalOps(&context_ctx).select_context(index);
                }
            }
        ) {{cells}}
    });

    let dragged = DragHost(ctx).file_row_drag(target, &row);
    MenuHost(ctx).row_menu(dragged, index)
}

fn cell(index: usize, row: &Row, column: Column, is_tree_container: bool) -> AnyView {
    #[cfg(not(test))]
    let _ = index;
    let current_owner = !is_tree_container
        && matches!(
            (row, column),
            (Row::File(entry), Column::Owner) if EntryPresentation::owner(entry).current
        );
    let align_end = column == Column::Size;

    let text_cell = |value: String| {
        let hint = wrap_tokens(&value);
        AnyView::new(view! {
            HintTooltip(text = hint) {
                text(class = "gds-files-meta-text") {{value}}
            }
        })
    };

    let content = if is_tree_container {
        AnyView::new(())
    } else {
        match (row, column) {
            (Row::File(entry), Column::Modified) => AnyView::new(view! {
                TimestampView(value = Signal::stored_local(entry.modified))
            }),
            (Row::File(entry), Column::Accessed) => AnyView::new(view! {
                TimestampView(value = Signal::stored_local(entry.details.accessed))
            }),
            (Row::Trash(entry), Column::Modified) => AnyView::new(view! {
                TimestampView(value = Signal::stored_local(entry.deleted_at))
            }),
            (Row::File(entry), Column::Name) => text_cell(entry.label().to_owned()),
            (Row::File(entry), Column::Type) => text_cell(EntryPresentation::type_label(entry)),
            (Row::File(entry), Column::DetailedType) => {
                text_cell(EntryPresentation::detailed_type(entry))
            }
            (Row::File(entry), Column::Size) => text_cell(EntryPresentation::size_label(entry)),
            (Row::File(entry), Column::Owner) => text_cell(EntryPresentation::owner(entry).text),
            (Row::File(entry), Column::Group) => text_cell(EntryPresentation::group(entry)),
            (Row::File(entry), Column::Permissions) => {
                entry.details.permissions.as_ref().map_or_else(
                    || text_cell("—".to_owned()),
                    |permissions| {
                        let hint = permissions.octal();
                        let sym = permissions.symbols();
                        AnyView::new(view! {
                            HintTooltip(text = hint) {
                                text(class = "gds-files-meta-text") {{sym}}
                            }
                        })
                    },
                )
            }
            _ => text_cell(String::new()),
        }
    };

    let cell_ref = NodeRef::new();
    #[cfg(test)]
    super::tests::record_row_cell_node(index, column, cell_ref);

    AnyView::new(view! {
        box(
            node_ref = cell_ref,
            class = format!("gds-files-meta-cell {}", column_width_class(column)),
            attr:data-current-owner = current_owner.then(|| "true".to_owned()),
            attr:data-align-end = align_end.then(|| "true".to_owned())
        ) {{content}}
    })
}
