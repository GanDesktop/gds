//! Anchored menus, context menu triggers, keyboard Escape handling, and the menu overlay host.

use std::path::PathBuf;
use std::rc::Rc;

use gds::app::Gds;
use gds::i18n;
use gds::ui::button::{ApplicationMenuButtonProps, IconButtonProps};
use gds::ui::feedback::dialog::{DialogDecision, DialogSize, ModalDialogProps};
use gds::ui::menu::{AnchoredMenuProps, MenuEntry, MenuIcon, PointMenuProps, render_entries};
use gds::ui::{IconName, Shortcut};
use zgui::geom::{Css, CssPx, Point};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, UnsyncCallback, enter_non_reactive_zone, on_cleanup_local};
use zgui::view;
use zgui::view::{EventCx, events};
use zgui::vocab::{Key, KeyEvent, Modifiers, NamedKey, PointerButton};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use super::super::inspection::Inspection;
use super::actions::{show_about, show_help};
use super::columns::{apply_columns, columns_dialog};
use super::custom_actions;
use super::entries::context_popup_entries;
use crate::{
    entities::{file::ViewMode, location::Location},
    pages::workspace::{
        operations::{Lifecycle, LocalOps},
        projection::{Geometry, UiState, geometry::RectF},
        state::{
            context::Context,
            menus::{DirectoryTarget, SelectionTarget, Surface},
        },
    },
    shared::ui::actions::Command,
};

pub(super) fn anchored_menu_surface(
    anchor: NodeRef,
    open: Signal<bool, LocalStorage>,
    on_close: UnsyncCallback<()>,
    placement: Placement,
    build_entries: Rc<dyn Fn() -> Vec<MenuEntry>>,
) -> AnyView {
    AnyView::new(view! {
        AnchoredMenu(
            anchor = anchor,
            placement = placement,
            class = "gds-files-menu-content",
            open = Binding::controlled(open, move |next: bool| {
                if !next {
                    on_close.run(());
                }
            }),
        ) {
            {render_entries(build_entries())}
        }
    })
}

fn toggle_page_menu(ctx: &Context) {
    ctx.services().menus.surface.update(|surface| {
        *surface = if matches!(surface, Surface::Page) {
            Surface::Closed
        } else {
            Surface::Page
        };
    });
}

fn is_context_menu_shortcut(ev: &EventCx<'_, events::KeyDown>) -> bool {
    if ev.repeat {
        return false;
    }
    let mods = ev.modifiers.held();
    (ev.key == Key::Named(NamedKey::ContextMenu) && mods.is_empty())
        || (ev.key == Key::Named(NamedKey::F10) && mods == Modifiers::SHIFT)
}

fn selection_menu_position(
    ctx: &Context,
    index: usize,
    grid: bool,
    scale: f32,
    port: RectF,
) -> (f32, f32) {
    let geometry = Geometry(ctx);
    let tile = if grid {
        geometry.grid_geometry_untracked().tile(index, scale)
    } else {
        let row = geometry.list_row_height_untracked();
        RectF::new(0.0, row * index as f32, 0.0, row)
    };
    let scroll = ctx.focus().list.scroll_position().offset;
    let sx = scroll.x.0 / scale;
    let sy = scroll.y.0 / scale;
    let x = port.x + (tile.x - sx + 11.0).clamp(0.0, port.width);
    let y = port.y + ((tile.y + tile.height) - sy).clamp(0.0, port.height);
    (x, y)
}

fn install_menu_validity_effect(ctx: &Context) {
    let origin = ctx.clone();
    let validity_fx = RenderEffect::new(move |_| {
        let valid = match origin.services().menus.surface.get() {
            Surface::Selection { target, .. } => origin.read(|state| target.matches_state(state)),
            Surface::Directory { target, .. } => origin.read(|state| target.matches_state(state)),
            Surface::RemoteDirectory { tab, address, .. } => origin.read(|state| {
                state.tab().id == tab
                    && matches!(
                        &state.tab().contents,
                        crate::pages::workspace::state::model::Contents::Remote { listing, .. }
                            if listing.address == address
                    )
            }),
            Surface::ArchiveDirectory { tab, address, .. } => {
                origin.read(|state| super::archive::archive_surface_matches(state, tab, &address))
            }
            Surface::Trash { tab, .. } => origin.read(|state| {
                state.tab().id == tab
                    && matches!(state.tab().navigation.location(), Location::Trash)
            }),
            Surface::Tab { id, .. } => {
                origin.read(|state| state.tabs.iter().any(|tab| tab.id == id))
            }
            _ => true,
        };
        if !valid {
            origin.services().menus.close();
        }
    });
    on_cleanup_local(move || drop(validity_fx));
}

fn columns_modal_dialog(ctx: &Context) -> AnyView {
    let columns_open = Signal::derive_local({
        let ctx = ctx.clone();
        move || matches!(ctx.services().menus.surface.get(), Surface::Columns { .. })
    });
    let close_columns = ctx.clone();
    let decision_columns = ctx.clone();
    let content_columns = ctx.clone();

    AnyView::new(view! {
        ModalDialog(
            open = Binding::controlled(
                columns_open,
                move |next: bool| {
                    if !next {
                        close_columns.services().menus.close();
                    }
                }
            ),
            size = DialogSize::Md,
            close_on_confirm = false,
            on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                match decision {
                    DialogDecision::Confirm => {
                        if let Surface::Columns {
                            location,
                            layout,
                            scope,
                        } = decision_columns.services().menus.surface.get_untracked()
                        {
                            apply_columns(
                                &decision_columns,
                                location,
                                Some(layout.get_untracked()),
                                scope.get_untracked(),
                            );
                        }
                    }
                    DialogDecision::Cancel | DialogDecision::Dismiss => {
                        decision_columns.services().menus.close();
                    }
                }
            }),
            class = "gds-files-columns-dialog",
        ) {
            {{
                let c = content_columns.clone();
                move || columns_dialog(&c)
            }}
        }
    })
}

#[derive(Clone, PartialEq, Eq)]
enum ContextPopupKey {
    Selection(SelectionTarget),
    Directory(DirectoryTarget),
    RemoteDirectory(u64, gds::service::remote::Address),
    ArchiveDirectory(u64, gds::service::archive::ArchiveAddress),
    Trash(u64),
    Tab(u64),
    Volume(String),
    QuickAccessSection,
    QuickAccessItem(PathBuf),
    History(u64, Vec<(usize, Location)>),
}

#[derive(Clone, PartialEq, Eq)]
struct ContextPopupDescriptor {
    key: ContextPopupKey,
    x_bits: u32,
    y_bits: u32,
}

impl ContextPopupDescriptor {
    fn from_surface(ctx: &Context, surface: &Surface) -> Option<Self> {
        let (key, x, y) = match surface {
            Surface::Selection { target, x, y } => ctx
                .read_untracked(|state| target.resolve_row(state).is_some())
                .then(|| (ContextPopupKey::Selection(target.clone()), *x, *y))?,
            Surface::Directory { target, x, y } => {
                (ContextPopupKey::Directory(target.clone()), *x, *y)
            }
            Surface::RemoteDirectory { tab, address, x, y } => (
                ContextPopupKey::RemoteDirectory(*tab, address.clone()),
                *x,
                *y,
            ),
            Surface::ArchiveDirectory { tab, address, x, y } => (
                ContextPopupKey::ArchiveDirectory(*tab, address.clone()),
                *x,
                *y,
            ),
            Surface::Trash { tab, x, y } => (ContextPopupKey::Trash(*tab), *x, *y),
            Surface::Tab { id, x, y } => ctx
                .read_untracked(|state| state.tabs.iter().any(|tab| tab.id == *id))
                .then_some((ContextPopupKey::Tab(*id), *x, *y))?,
            Surface::Volume { volume, x, y } => {
                (ContextPopupKey::Volume(volume.object.clone()), *x, *y)
            }
            Surface::QuickAccessSection { x, y } => (ContextPopupKey::QuickAccessSection, *x, *y),
            Surface::QuickAccessItem { path, x, y } => {
                (ContextPopupKey::QuickAccessItem(path.clone()), *x, *y)
            }
            Surface::History { tab, visits, x, y } => {
                (ContextPopupKey::History(*tab, visits.clone()), *x, *y)
            }
            Surface::Closed
            | Surface::Application
            | Surface::Page
            | Surface::Sort
            | Surface::Status(_)
            | Surface::Columns { .. } => return None,
        };
        Some(Self {
            key,
            x_bits: x.to_bits(),
            y_bits: y.to_bits(),
        })
    }

    fn position(&self) -> Point<CssPx, Css> {
        Point::new(
            CssPx(f32::from_bits(self.x_bits)),
            CssPx(f32::from_bits(self.y_bits)),
        )
    }
}

fn render_context_popup_entries(ctx: &Context) -> Vec<AnyView> {
    let surface = ctx.services().menus.surface.get_untracked();
    let entries = {
        let _z = enter_non_reactive_zone();
        context_popup_entries(ctx, surface)
            .map(|(_, _, entries)| entries)
            .unwrap_or_default()
    };
    render_entries(entries)
}

fn open_context_surface(ctx: &Context, surface: Surface) {
    ctx.services().menus.set_surface(surface.clone());
    custom_actions::start_plugin_menu_probe(ctx, &surface);
}

fn context_popup(ctx: &Context) -> AnyView {
    let descriptor = Signal::derive_local({
        let ctx = ctx.clone();
        move || {
            let surface = ctx.services().menus.surface.get();
            let _z = enter_non_reactive_zone();
            ContextPopupDescriptor::from_surface(&ctx, &surface)
        }
    });
    let generation = ctx.services().menus.plugin_probe.generation();
    let gen_ctx = ctx.clone();
    let gen_fx = RenderEffect::new(move |prev: Option<Option<ContextPopupDescriptor>>| {
        let current = descriptor.get();
        if let (Some(Some(prior)), Some(cur)) = (&prev, &current)
            && prior != cur
        {
            gen_ctx.services().menus.plugin_probe.bump_generation();
        }
        current
    });
    on_cleanup_local(move || drop(gen_fx));

    let hold_ctx = ctx.clone();
    let position = Signal::derive_local(move || {
        let desc = descriptor.get();
        if hold_ctx.services().menus.plugin_probe.holding_popup() {
            None
        } else {
            desc.map(|desc| desc.position())
        }
    });
    let close = ctx.clone();
    let entries_ctx = ctx.clone();
    AnyView::new(view! {
        PointMenu(
            position = Binding::controlled(position, move |next: Option<Point<CssPx, Css>>| {
                if next.is_none() {
                    close.services().menus.close();
                }
            }),
            generation = generation,
            class = "gds-files-menu-content",
        ) {
            {render_context_popup_entries(&entries_ctx)}
        }
    })
}

pub(super) fn menu_key(ctx: &Context, event: &KeyEvent) -> bool {
    if !ctx.services().menus.is_open() {
        return false;
    }
    if event.key == Key::Named(NamedKey::Escape) {
        ctx.services().menus.close();
        return true;
    }
    false
}

fn app_entry(
    ctx: &Context,
    label: String,
    icon: IconName,
    shortcut: Option<Shortcut>,
    disabled: bool,
    action: impl Fn(&Context) + 'static,
) -> MenuEntry {
    let weak = ctx.downgrade();
    MenuEntry::Item {
        label,
        icon: Some(MenuIcon::from(icon)),
        tooltip: None,
        shortcut,
        disabled,
        destructive: false,
        on_select: UnsyncCallback::new(move |()| {
            if let Some(ctx) = weak.upgrade() {
                ctx.services().owner.with(|| action(&ctx));
            }
        }),
    }
}

fn app_entries(ctx: &Context) -> Vec<MenuEntry> {
    let in_picker = ctx.read_untracked(|state| state.picker.is_some());
    let lifecycle = Lifecycle(ctx);
    let undo_enabled = lifecycle.history_available(false);
    let redo_enabled = lifecycle.history_available(true);
    let mut entries = vec![
        app_entry(
            ctx,
            lifecycle.history_label(false),
            IconName::Undo2,
            Some(Command::Undo.shortcut()),
            !undo_enabled,
            |c| LocalOps(c).replay(false),
        ),
        app_entry(
            ctx,
            lifecycle.history_label(true),
            IconName::Redo2,
            Some(Command::Redo.shortcut()),
            !redo_enabled,
            |c| LocalOps(c).replay(true),
        ),
        MenuEntry::Separator,
        app_entry(
            ctx,
            i18n::text_untracked(Command::NewWindow.label_id()),
            IconName::Plus,
            Some(Command::NewWindow.shortcut()),
            in_picker,
            |c| {
                let path = c.read_untracked(|state| {
                    state
                        .tab()
                        .navigation
                        .path()
                        .unwrap_or(&state.home)
                        .to_owned()
                });
                (c.services().new_window)(path);
            },
        ),
        app_entry(
            ctx,
            i18n::text_untracked(Command::Settings.label_id()),
            IconName::Settings,
            Some(Command::Settings.shortcut()),
            false,
            |c| UiState(c).show_settings(),
        ),
        app_entry(
            ctx,
            i18n::text_untracked(Command::Help.label_id()),
            IconName::BookOpen,
            Some(Command::Help.shortcut()),
            false,
            show_help,
        ),
    ];
    if Gds::current().ui().logs().is_enabled() {
        entries.push(MenuEntry::Item {
            label: i18n::text_untracked("logs-title"),
            icon: Some(MenuIcon::from(IconName::List)),
            tooltip: None,
            shortcut: Some(Shortcut::new(
                Key::character("l"),
                Modifiers::CONTROL | Modifiers::SHIFT,
            )),
            disabled: false,
            destructive: false,
            on_select: UnsyncCallback::new(|()| {
                gds::ui::logs::open();
            }),
        });
    }
    entries.push(app_entry(
        ctx,
        i18n::text_untracked("about"),
        IconName::Info,
        None,
        false,
        show_about,
    ));
    entries
}

pub(super) fn app_menu(ctx: &Context) -> AnyView {
    let anchor = NodeRef::new();
    let click_ctx = ctx.clone();
    let entries_ctx = ctx.clone();
    let close_ctx = ctx.clone();
    let open = Signal::derive_local({
        let ctx = ctx.clone();
        move || matches!(ctx.services().menus.surface.get(), Surface::Application)
    });
    let menu_content = anchored_menu_surface(
        anchor,
        open,
        UnsyncCallback::new(move |()| close_ctx.services().menus.close()),
        Placement::new(Side::Bottom, Align::Start),
        Rc::new(move || app_entries(&entries_ctx)),
    );
    AnyView::new(view! {
        box(class = "gds-files-menu-anchor") {
            ApplicationMenuButton(
                node_ref = anchor,
                label = Signal::derive_local(|| i18n::text("app-menu")),
                application = gds::ui::about::Application::try_cargo("gds-files"),
                shortcut = Some(Command::Menu.shortcut()),
                active = open,
                on:click = move |_| show_app_menu(&click_ctx)
            ) {}
            {menu_content}
        }
    })
}

pub(super) fn show_app_menu(ctx: &Context) {
    ctx.services().menus.surface.update(|surface| {
        *surface = if matches!(surface, Surface::Application) {
            Surface::Closed
        } else {
            Surface::Application
        };
    });
}

pub(super) fn page_menu(ctx: &Context, entries: fn(&Context) -> Vec<MenuEntry>) -> AnyView {
    let anchor = NodeRef::new();
    let click_ctx = ctx.clone();
    let entries_ctx = ctx.clone();
    let close_ctx = ctx.clone();
    let open = Signal::derive_local({
        let ctx = ctx.clone();
        move || matches!(ctx.services().menus.surface.get(), Surface::Page)
    });
    let menu_content = anchored_menu_surface(
        anchor,
        open,
        UnsyncCallback::new(move |()| close_ctx.services().menus.close()),
        Placement::new(Side::Bottom, Align::End),
        Rc::new(move || entries(&entries_ctx)),
    );
    AnyView::new(view! {
        box(class = "gds-files-menu-anchor") {
            IconButton(
                node_ref = anchor,
                icon = IconName::Ellipsis,
                label = Signal::derive_local(|| i18n::text("page-tools")),
                active = open,
                on:click = move |_| toggle_page_menu(&click_ctx)
            ) {}
            {menu_content}
        }
    })
}

pub(super) fn show_context_menu(ctx: &Context) {
    let list = ctx.focus().list;
    let Some(bounds) = gds::ui::support::node_css_bounds(&list) else {
        return;
    };
    let scale = gds::ui::support::node_scale(&list);
    let port = RectF::new(
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0.max(1.0),
        bounds.size.height.0.max(1.0),
    );

    let (target, grid) = ctx.read_untracked(|state| {
        let tab = state.tab();
        let target = tab
            .navigation
            .view()
            .cursor
            .as_ref()
            .filter(|key| tab.navigation.view().selection.contains(key))
            .and_then(|key| tab.rows.iter().position(|row| row.key() == *key))
            .or_else(|| {
                tab.rows
                    .iter()
                    .position(|row| tab.navigation.view().selection.contains(&row.key()))
            })
            .map(|index| (index, tab.rows[index].key()));
        (target, tab.mode == ViewMode::Grid)
    });

    if let Some((index, target)) = target {
        let (x, y) = selection_menu_position(ctx, index, grid, scale, port);
        let surface = Surface::Selection {
            target: ctx.read_untracked(|state| SelectionTarget::from_state(state, target)),
            x,
            y,
        };
        open_context_surface(ctx, surface);
    } else if ctx
        .read_untracked(|state| matches!(state.tab().navigation.location(), Location::Trash))
    {
        let tab = ctx.read_untracked(|state| state.tab().id);
        open_context_surface(
            ctx,
            Surface::Trash {
                tab,
                x: port.x + 11.0,
                y: port.y + 11.0,
            },
        );
    } else if let Some(target) = ctx.read_untracked(DirectoryTarget::from_state) {
        open_context_surface(
            ctx,
            Surface::Directory {
                target,
                x: port.x + 11.0,
                y: port.y + 11.0,
            },
        );
    } else if let Some((tab, address)) = ctx.read_untracked(|state| {
        let tab = state.tab();
        match &tab.contents {
            crate::pages::workspace::state::model::Contents::Remote { listing, .. }
                if !tab.navigation.is_loading() =>
            {
                Some((tab.id, listing.address.clone()))
            }
            _ => None,
        }
    }) {
        open_context_surface(
            ctx,
            Surface::RemoteDirectory {
                tab,
                address,
                x: port.x + 11.0,
                y: port.y + 11.0,
            },
        );
    } else if let Some(surface) = ctx.read_untracked(|state| {
        super::archive::archive_directory_surface(state, port.x + 11.0, port.y + 11.0)
    }) {
        open_context_surface(ctx, surface);
    }
}

pub(super) fn row_menu(ctx: &Context, target_view: AnyView, index: usize) -> AnyView {
    let Some(row) = ctx.read_untracked(|state| state.tab().rows.get(index).cloned()) else {
        return target_view;
    };
    let clicked = row.key();
    let open = ctx.clone();
    AnyView::new(view! {
        box(
            class = "gds-files-menu-wrap",
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Secondary) {
                    ev.stop_propagation();
                    let current_index = open.read_untracked(|state| {
                        state.tab().rows.iter().position(|row| row.key() == clicked)
                    });
                    if let Some(current_index) = current_index {
                        LocalOps(&open).select_context(current_index);
                        let surface = Surface::Selection {
                            target: open.read_untracked(|state| {
                                SelectionTarget::from_state(state, clicked.clone())
                            }),
                            x: ev.position.x.0,
                            y: ev.position.y.0,
                        };
                        open_context_surface(&open, surface);
                    }
                }
            }
        ) {
            {target_view}
        }
    })
}

pub(super) fn context_menu_region(
    ctx: &Context,
    full_width: bool,
    target_view: AnyView,
    build: impl Fn(f32, f32) -> Surface + 'static,
) -> AnyView {
    let host_ref = NodeRef::new();
    let build = Rc::new(build);
    let open_ptr = ctx.clone();
    let build_ptr = Rc::clone(&build);
    let open_ctx = ctx.clone();
    let build_ctx = Rc::clone(&build);
    let open_key = ctx.clone();
    AnyView::new(view! {
        box(
            node_ref = host_ref,
            class = "gds-files-menu-wrap",
            style:flex-direction = full_width.then(|| "column".to_owned()),
            style:width = full_width.then(|| "100%".to_owned()),
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Secondary) {
                    ev.prevent_default();
                    ev.stop_propagation();
                    open_context_surface(&open_ptr, build_ptr(ev.position.x.0, ev.position.y.0));
                }
            },
            on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                ev.prevent_default();
                ev.stop_propagation();
                open_context_surface(&open_ctx, build_ctx(ev.position.x.0, ev.position.y.0));
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if is_context_menu_shortcut(ev)
                    && let Some(bounds) = host_ref.window_bounds()
                {
                    let scale = host_ref.scale().max(0.01);
                    let x = (bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale;
                    let y = (bounds.origin.y.0 + bounds.size.height.0 * 0.5) / scale;
                    ev.prevent_default();
                    ev.stop_propagation();
                    open_context_surface(&open_key, build(x, y));
                }
            }
        ) {
            {target_view}
        }
    })
}

pub(super) fn directory_menu(ctx: &Context, target_view: AnyView) -> AnyView {
    let open = ctx.clone();
    let trigger = move |x: f32, y: f32| {
        if let Some(tab) = open.read_untracked(|state| {
            matches!(state.tab().navigation.location(), Location::Trash).then_some(state.tab().id)
        }) {
            open_context_surface(&open, Surface::Trash { tab, x, y });
        } else if let Some(target) = open.read_untracked(DirectoryTarget::from_state) {
            open_context_surface(&open, Surface::Directory { target, x, y });
        } else if let Some((tab, address)) = open.read_untracked(|state| {
            let tab = state.tab();
            match &tab.contents {
                crate::pages::workspace::state::model::Contents::Remote { listing, .. }
                    if !tab.navigation.is_loading() =>
                {
                    Some((tab.id, listing.address.clone()))
                }
                _ => None,
            }
        }) {
            open_context_surface(&open, Surface::RemoteDirectory { tab, address, x, y });
        } else if let Some(surface) =
            open.read_untracked(|state| super::archive::archive_directory_surface(state, x, y))
        {
            open_context_surface(&open, surface);
        }
    };
    let trigger_menu = trigger.clone();
    AnyView::new(view! {
        box(
            class = "gds-files-directory-surface",
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Secondary) {
                    ev.stop_propagation();
                    trigger(ev.position.x.0, ev.position.y.0);
                }
            },
            on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                ev.prevent_default();
                ev.stop_propagation();
                trigger_menu(ev.position.x.0, ev.position.y.0);
            }
        ) {
            {target_view}
        }
    })
}

pub(super) fn tab_menu(ctx: &Context, target_view: AnyView, id: u64) -> AnyView {
    let host_ref = NodeRef::new();
    let open_ptr = ctx.clone();
    let open_ctx = ctx.clone();
    let open_key = ctx.clone();
    AnyView::new(view! {
        box(
            node_ref = host_ref,
            class = "gds-files-menu-wrap gds-files-sidebar-row-wrap",
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                if ev.button == Some(PointerButton::Secondary) {
                    ev.stop_propagation();
                    open_ptr.services().menus.surface.set(Surface::Tab {
                        id,
                        x: ev.position.x.0,
                        y: ev.position.y.0,
                    });
                }
            },
            on:context_menu = move |ev: &mut EventCx<'_, events::ContextMenu>| {
                ev.prevent_default();
                ev.stop_propagation();
                open_ctx.services().menus.surface.set(Surface::Tab {
                    id,
                    x: ev.position.x.0,
                    y: ev.position.y.0,
                });
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if is_context_menu_shortcut(ev)
                    && let Some(bounds) = host_ref.window_bounds()
                {
                    let scale = host_ref.scale().max(0.01);
                    let x = (bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale;
                    let y = (bounds.origin.y.0 + bounds.size.height.0 * 0.5) / scale;
                    ev.prevent_default();
                    ev.stop_propagation();
                    open_key.services().menus.surface.set(Surface::Tab { id, x, y });
                }
            }
        ) {
            {target_view}
        }
    })
}

pub(super) fn menu_overlay(ctx: &Context) -> AnyView {
    install_menu_validity_effect(ctx);
    let popup_view = context_popup(ctx);
    let columns_dialog_view = columns_modal_dialog(ctx);
    let item_editor_view = Inspection(ctx).item_editor_dialog();

    AnyView::new(view! {
        box(class = "gds-files-menu-overlay") {
            {popup_view}
            {columns_dialog_view}
            {item_editor_view}
        }
    })
}
