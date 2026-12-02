//! Terminal session navigation rail with active indicators, keytips, tooltips, and close actions.

use gds::{
    appearance::tokens,
    i18n,
    ui::{
        HeldModifier, IconButtonProps, IconName, IconProps, Shortcut,
        feedback::tooltip::DetailsTooltipProps,
        keytips::{KeytipRegistry, anchor_when},
        navigation::{
            CornerActionProps, CornerButtonProps, HoverActionProps, NavItemLabelProps, NavItemProps,
        },
        sidebar::SidebarPresentation,
    },
};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, Signal, UnsyncCallback};
use zgui::view;
use zgui::view::{EventCx, events};
use zgui::vocab::{Key, Modifiers, NamedKey, Role};

use super::TerminalDock;
use crate::pages::workspace::state::{
    context::Context,
    dock::{Dock, SessionEntry},
};

pub(super) fn render_session_rail(
    ctx: &Context,
    dock: &Dock,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    sidebar_width: Signal<f32, LocalStorage>,
) -> AnyView {
    let rail_node = dock.inner.rail_node;
    let rev_sig = dock.inner.revision;
    let active_sig = dock.active;
    let dock_list = dock.clone();
    let c_rail_key = ctx.clone();
    let c_list = ctx.clone();

    AnyView::new(view! {
        column(
            node_ref = rail_node,
            class = "gds-files-terminal-rail",
            tabindex = Focus::Sequential,
            a11y:role = Role::TabList,
            a11y:label = move || i18n::text("settings-terminal"),
            style:width = move || Some(format!("{:.2}px", sidebar_width.get())),
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if !ev.repeat
                    && TerminalDock(&c_rail_key).handle_terminal_shortcut(&ev.key, ev.modifiers)
                {
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            },
        ) {
            {move || {
                let _ = rev_sig.get();
                dock_list
                    .session_snapshot()
                    .into_iter()
                    .map(|entry| render_session_row(&c_list, entry, active_sig, presentation))
                    .collect::<Vec<_>>()
            }}
        }
    })
}

fn render_session_row(
    ctx: &Context,
    entry: SessionEntry,
    active_sig: RwSignal<Option<u64>, LocalStorage>,
    presentation: Signal<SidebarPresentation, LocalStorage>,
) -> AnyView {
    let id = entry.id;
    let selected = Signal::derive_local(move || active_sig.get() == Some(id));
    let c_select = ctx.clone();
    let c_middle = ctx.clone();
    let c_close_hover = ctx.clone();
    let c_close_corner = ctx.clone();
    let c_reveal = ctx.clone();
    let c_row_key = ctx.clone();
    let entry_for_term = entry.clone();
    let entry_for_title = entry.clone();
    let entry_for_summary = entry.clone();
    let entry_for_details = entry;

    let summary_sig = Signal::derive_local(move || entry_for_summary.display_title());
    let details_sig = Signal::derive_local(move || entry_for_details.detail_lines());

    let shortcut_target = Signal::derive_local(move || {
        let focused = zgui::view::current_host()
            .and_then(|host| host.focused().try_get().flatten())
            .is_some_and(|node| {
                let dock_root = c_reveal.services().terminals.inner.dock_node;
                dock_root.get_untracked() == Some(node) || dock_root.contains(node)
            });
        selected.get() && focused
    });

    let expanded_shortcut_target =
        Signal::derive_local(move || shortcut_target.get() && presentation.get().actions_visible());
    let collapsed_shortcut_target =
        Signal::derive_local(move || shortcut_target.get() && presentation.get().is_collapsed());

    let ctrl_revealed = Signal::derive_local(move || {
        let held_ctrl = KeytipRegistry::current()
            .is_some_and(|reg| reg.held().get() == Some(HeldModifier::Ctrl));
        held_ctrl && shortcut_target.get()
    });
    let expanded_ctrl_revealed =
        Signal::derive_local(move || ctrl_revealed.get() && presentation.get().actions_visible());
    let collapsed_ctrl_revealed =
        Signal::derive_local(move || ctrl_revealed.get() && presentation.get().is_collapsed());

    let close_shortcut = Shortcut::new(Key::character("w"), Modifiers::CONTROL);
    let corner_close_shortcut = close_shortcut.clone();
    let corner_ref = NodeRef::new();
    anchor_when(corner_ref, corner_close_shortcut, collapsed_shortcut_target);
    let close_action = AnyView::new(view! {
        IconButton(
            icon = IconName::Close,
            label = Signal::derive_local(|| i18n::text("files-terminal-end")),
            size = zgui_ui::ButtonSize::IconXs,
            shortcut = Some(close_shortcut.clone()),
            shortcut_enabled = expanded_shortcut_target,
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                TerminalDock(&c_close_hover).close_terminal_session(id);
            },
        )
    });
    let trailing_view = AnyView::new(view! {
        HoverAction(
            status = AnyView::new(()),
            action = Some(close_action),
            revealed = expanded_ctrl_revealed,
        )
    });

    AnyView::new(view! {
        box(class = "gds-files-terminal-row") {
            DetailsTooltip(
                summary = summary_sig,
                details = details_sig,
            ) {
                NavItem(
                    selected = selected,
                    presentation = Some(presentation),
                    tooltip_enabled = false,
                    icon = Some(AnyView::new(view! {
                        Icon(
                            name = IconName::Terminal,
                            size = tokens::SIDEBAR_ICON_SIZE,
                        )
                    })),
                    label = Some(AnyView::new(view! {
                        NavItemLabel {
                            {move || entry_for_title.display_title()}
                        }
                    })),
                    trailing = Some(trailing_view),
                    on_click = Some(UnsyncCallback::new(move |()| {
                        if c_select.services().terminals.inner.sealed.get() {
                            return;
                        }
                        let _ = c_select.services().terminals.active.try_set(Some(id));
                        entry_for_term.terminal.focus();
                    })),
                    on_middle_click = Some(UnsyncCallback::new(move |()| {
                        TerminalDock(&c_middle).close_terminal_session(id);
                    })),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if ev.key == Key::Named(NamedKey::F2) && ev.modifiers.is_empty() {
                            TerminalDock(&c_row_key).begin_terminal_rename(id);
                            ev.prevent_default();
                            ev.stop_propagation();
                        } else if close_shortcut.matches(&ev.key, ev.modifiers) {
                            TerminalDock(&c_row_key).close_terminal_session(id);
                            ev.prevent_default();
                            ev.stop_propagation();
                        }
                    },
                ) {
                    CornerAction(
                        revealed = collapsed_ctrl_revealed,
                        button = AnyView::new(view! {
                            CornerButton(
                                node_ref = Some(corner_ref),
                                icon = IconName::Close,
                                label = Signal::derive_local(|| i18n::text("files-terminal-end")),
                                on:click = move |_| {
                                    TerminalDock(&c_close_corner).close_terminal_session(id);
                                },
                            )
                        }),
                    ) {}
                }
            }
        }
    })
}
