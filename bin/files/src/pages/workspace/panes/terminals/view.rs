//! Terminal dock composite view: header bar, active terminal pane, drop target, and rename modal.

use gds::{
    appearance::{motion, tokens},
    i18n,
    service::terminal::Status,
    ui::{
        IconButtonProps, IconName, IconProps, Shortcut,
        drag::ExternalFileDrop,
        feedback::{
            dialog::{
                DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps,
                DialogTitleProps, ModalDialogProps,
            },
            tooltip::DetailsTooltipProps,
        },
        sidebar::{SideBarSectionTitleProps, SidebarPresentation},
        terminal::TerminalViewProps,
    },
};
use zgui::prelude::*;
use zgui::reactive::{Signal, UnsyncCallback, enter_non_reactive_zone};
use zgui::view;
use zgui::view::{EventCx, events};
use zgui::vocab::{Key, Modifiers, NamedKey};
use zgui_ui::InputProps;
use zgui_ui_primitives::Binding;

use super::rail::render_session_rail;
use super::resize::render_resize_handle;
use super::{TerminalDock, install_terminals_stylesheet};
use crate::pages::workspace::{
    panes::{DragHost, ImeComposition},
    projection::Geometry,
    state::{
        context::{Context, local_memo},
        dock::Dock,
    },
};

const COLLAPSED_ACTION_INSET: f32 =
    (tokens::COLLAPSED_SIDEBAR_WIDTH - 2.0 * tokens::SIDEBAR_PADDING - tokens::ICON_BUTTON_SIZE)
        / 2.0;

impl TerminalDock<'_> {
    pub(in crate::pages::workspace) fn terminal_view(&self) -> AnyView {
        install_terminals_stylesheet();

        let dock = self.0.services().terminals.clone();
        let maximized_sig = dock.inner.maximized;
        let dock_node = dock.inner.dock_node;
        let presentation = self.0.sidebar_presentation();
        let sidebar_width = self.0.sidebar_width();

        let visible_sig = Signal::derive_local({
            let c = self.0.clone();
            move || TerminalDock(&c).terminal_visible()
        });
        let open_target = Signal::derive_local(move || if visible_sig.get() { 1.0 } else { 0.0 });
        let open_progress = motion::use_transition(open_target, motion::WORKSPACE_DURATION_MS);

        let micro_height = Signal::derive_local({
            let c = self.0.clone();
            move || Geometry(&c).height_tier() == gds::ui::window::HeightTier::Micro
        });
        let max_target = Signal::derive_local(move || {
            if maximized_sig.get() || micro_height.get() {
                1.0
            } else {
                0.0
            }
        });
        let max_progress = motion::use_transition(max_target, motion::WORKSPACE_DURATION_MS);

        let dock_for_height = dock.clone();
        let c_dock_key = self.0.clone();

        let resize_handle = render_resize_handle(self.0, &dock, max_progress, sidebar_width);
        let header_view =
            render_dock_header(self.0, &dock, presentation, sidebar_width, micro_height);
        let rail_view = render_session_rail(self.0, &dock, presentation, sidebar_width);
        let pane_view = render_terminal_pane(self.0, &dock);
        let rename_dialog_view = render_rename_dialog(self.0, &dock);

        AnyView::new(view! {
            box(
                node_ref = dock_node,
                class = "gds-files-terminal-dock",
                style:display = move || {
                    if open_progress.get() > 0.001 {
                        Some("flex".to_owned())
                    } else {
                        Some("none".to_owned())
                    }
                },
                style:height = move || {
                    let p = open_progress.get();
                    if p <= 0.001 {
                        Some("0px".to_owned())
                    } else {
                        let m = max_progress.get();
                        let base = dock_for_height.base_height();
                        let full = dock_for_height.maximized_height();
                        let target_h = base + (full - base) * m;
                        Some(format!("{:.1}px", target_h * p))
                    }
                },
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if !ev.repeat
                        && TerminalDock(&c_dock_key)
                            .handle_terminal_shortcut(&ev.key, ev.modifiers)
                    {
                        ev.prevent_default();
                        ev.stop_propagation();
                    }
                },
            ) {
                {resize_handle}
                {header_view}
                row(class = "gds-files-terminal-body") {
                    {rail_view}
                    {pane_view}
                }
                {rename_dialog_view}
            }
        })
    }
}

fn render_dock_header(
    ctx: &Context,
    dock: &Dock,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    sidebar_width: Signal<f32, LocalStorage>,
    micro_height: Signal<bool, LocalStorage>,
) -> AnyView {
    let active_sig = dock.active;
    let rev_sig = dock.inner.revision;
    let maximized_sig = dock.inner.maximized;
    let dock_node = dock.inner.dock_node;
    let c_new = ctx.clone();
    let c_cwd = ctx.clone();

    let cwd_disabled = Signal::derive_local({
        let c = ctx.clone();
        let dock = dock.clone();
        move || {
            let _ = rev_sig.get();
            let has_dir = TerminalDock(&c).active_local_directory().is_some();
            let running = active_sig
                .get()
                .and_then(|id| dock.find_session(id))
                .is_some_and(|entry| {
                    !entry.closing.get()
                        && entry.terminal.status().try_get() == Some(Status::Running)
                });
            !has_dir || !running
        }
    });

    let max_icon = Signal::derive_local(move || {
        if maximized_sig.get() {
            IconName::Minimize2
        } else {
            IconName::Maximize2
        }
    });
    let max_label = Signal::derive_local(move || {
        if maximized_sig.get() {
            i18n::text("files-terminal-restore")
        } else {
            i18n::text("files-terminal-maximize")
        }
    });

    let active_summary = Signal::derive_local({
        let dock = dock.clone();
        move || {
            let _ = rev_sig.get();
            active_sig
                .get()
                .and_then(|id| dock.find_session(id))
                .map_or_else(
                    || i18n::text("settings-terminal"),
                    |entry| entry.display_title(),
                )
        }
    });
    let active_details = Signal::derive_local({
        let dock = dock.clone();
        move || {
            let _ = rev_sig.get();
            active_sig
                .get()
                .and_then(|id| dock.find_session(id))
                .map_or_else(Vec::new, |entry| entry.detail_lines())
        }
    });

    AnyView::new(view! {
        row(class = "gds-files-terminal-header") {
            row(
                class = "gds-files-terminal-header__left",
                style:width = move || Some(format!("{:.2}px", sidebar_width.get())),
                style:padding-right = move || {
                    let pr = tokens::SIDEBAR_PADDING
                        + presentation.get().interpolate(0.0, COLLAPSED_ACTION_INSET);
                    Some(format!("{pr:.2}px"))
                },
            ) {
                box(
                    class = "gds-files-terminal-header__title-wrap",
                    var:--gds-sidebar-label-pct = move || {
                        Some(format!("{:.2}%", presentation.get().label_opacity() * 100.0))
                    },
                ) {
                    SideBarSectionTitle {
                        {move || i18n::text("settings-terminal")}
                    }
                }
                IconButton(
                    icon = IconName::Plus,
                    label = Signal::derive_local(|| i18n::text("files-terminal-new")),
                    shortcut = Some(Shortcut::new(Key::character("n"), Modifiers::CONTROL)),
                    shortcut_enabled = Signal::derive_local(move || {
                        zgui::view::current_host()
                            .and_then(|host| host.focused().try_get().flatten())
                            .is_some_and(|node| {
                                dock_node.get_untracked() == Some(node) || dock_node.contains(node)
                            })
                    }),
                    on:click = move |_| TerminalDock(&c_new).new_terminal(),
                )
            }
            row(class = "gds-files-terminal-header__right") {
                box(class = "gds-files-terminal-header__active-wrap") {
                    DetailsTooltip(summary = active_summary, details = active_details) {
                        text(class = "gds-files-terminal-header__active-title") {
                            {move || active_summary.get()}
                        }
                    }
                }
                IconButton(
                    icon = IconName::FolderInput,
                    label = Signal::derive_local(|| i18n::text("files-terminal-switch-directory")),
                    disabled = cwd_disabled,
                    on:click = move |_| TerminalDock(&c_cwd).switch_terminal_directory(),
                )
                Show(when = move || !micro_height.get()) {
                    IconButton(
                        icon = max_icon,
                        label = max_label,
                        on:click = move |_| {
                            maximized_sig.update(|m| *m = !*m);
                        },
                    )
                }
            }
        }
    })
}

fn render_terminal_pane(ctx: &Context, dock: &Dock) -> AnyView {
    let pane_node = dock.inner.pane_node;
    let active_sig = dock.active;
    let rev_sig = dock.inner.revision;
    let dock_pane = dock.clone();
    let c_pane = ctx.clone();
    let c_drop_vis = ctx.clone();
    let c_drop_int = ctx.clone();
    let c_drop_ext = ctx.clone();

    let pane_drop_attrs = DragHost(ctx).terminal_drop_target_attrs(
        pane_node,
        move || TerminalDock(&c_drop_vis).terminal_visible_untracked(),
        move |paths| {
            let _ = TerminalDock(&c_drop_int).paste_paths_to_active_terminal(paths);
        },
        UnsyncCallback::new(move |drop: ExternalFileDrop| {
            let pasted = TerminalDock(&c_drop_ext).paste_paths_to_active_terminal(&drop.paths);
            if let Some(handle) = drop.handle {
                if pasted {
                    handle.complete();
                } else {
                    handle.reject();
                }
            }
        }),
    );

    let drag_active = DragHost(&c_pane).drag_active();
    let active_terminal_id = local_memo({
        let dock = dock_pane.clone();
        move || {
            let _ = rev_sig.get();
            active_sig
                .get()
                .filter(|&id| dock.find_session(id).is_some())
        }
    });

    AnyView::new(view! {
        column(
            node_ref = pane_node,
            class = "gds-files-terminal-pane",
            {..pane_drop_attrs}
        ) {
            {{move || {
                let active_entry = active_terminal_id
                    .get()
                    .and_then(|id| dock_pane.find_session(id));
                let _z = enter_non_reactive_zone();
                let Some(entry) = active_entry else {
                    let c_empty = c_pane.clone();
                    return AnyView::new(view! {
                        box(class = "gds-files-terminal-empty") {
                            text {{move || {
                                let has_cwd = TerminalDock(&c_empty)
                                    .active_local_directory()
                                    .is_some();
                                i18n::text(if has_cwd {
                                    "files-terminal-empty"
                                } else {
                                    "files-terminal-cwd-unavailable"
                                })
                            }}}
                        }
                    });
                };

                let term = entry.terminal.clone();
                let c_keys = c_pane.clone();
                let on_key = UnsyncCallback::new(
                    move |(key, modifiers): (Key, Modifiers)| -> bool {
                        TerminalDock(&c_keys).handle_terminal_shortcut(&key, modifiers)
                    },
                );

                AnyView::new(view! {
                    TerminalView(
                        terminal = term,
                        paint_surface = false,
                        on_key = on_key,
                        drag_active = drag_active,
                        node_ref = entry.view_ref,
                        class = "gds-files-terminal-pane__surface",
                    )
                })
            }}}
        }
    })
}

fn render_rename_dialog(ctx: &Context, dock: &Dock) -> AnyView {
    let rename_sig = dock.inner.rename_dialog;
    let rename_open = Signal::derive_local(move || rename_sig.get().is_some());
    let rename_ime = ImeComposition::new();
    let c_open = ctx.clone();
    let c_decision = ctx.clone();
    let c_body = ctx.clone();

    AnyView::new(view! {
        ModalDialog(
            open = Binding::controlled(rename_open, move |next: bool| {
                if !next
                    && !c_open.services().terminals.inner.sealed.get()
                    && c_open
                        .services().terminals
                        .inner
                        .rename_dialog
                        .try_get_untracked()
                        .flatten()
                        .is_some()
                {
                    TerminalDock(&c_open).finish_terminal_rename(false);
                }
            }),
            on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                if c_decision.services().terminals.inner.sealed.get() {
                    return;
                }
                let dock = TerminalDock(&c_decision);
                match decision {
                    DialogDecision::Confirm => dock.finish_terminal_rename(true),
                    DialogDecision::Cancel | DialogDecision::Dismiss => {
                        dock.finish_terminal_rename(false);
                    }
                }
            }),
        ) {
            {{
                let dialog_ime = rename_ime.clone();
                let dialog_ctx = c_body.clone();
                move || {
                    dialog_ime.reset();
                    match rename_sig.get() {
                        None => AnyView::new(()),
                        Some(state) => {
                            let draft = state.draft;
                            let input_ref = state.input_ref;
                            let ime_attrs = dialog_ime.attrs();
                            let ime_key = dialog_ime.clone();
                            let c_enter = dialog_ctx.clone();
                            let c_esc = dialog_ctx.clone();
                            let c_actions = dialog_ctx.clone();
                            AnyView::new(view! {
                                column(class = "gds-files-terminal-rename-body") {
                                    DialogHeader {
                                        DialogTitle {
                                            row(class = "gds-files-terminal-rename-title") {
                                                Icon(name = IconName::Pencil) {}
                                                text {{i18n::text("files-terminal-rename")}}
                                            }
                                        }
                                    }
                                    Input(
                                        node_ref = input_ref,
                                        label = i18n::text("files-terminal-rename"),
                                        value = Binding::controlled(draft, move |next| draft.set(next)),
                                        {..ime_attrs},
                                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                            if ime_key.is_active() {
                                                return;
                                            }
                                            if ev.key == Key::Named(NamedKey::Enter)
                                                && ev.modifiers.is_empty()
                                            {
                                                TerminalDock(&c_enter).finish_terminal_rename(true);
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                            } else if ev.key == Key::Named(NamedKey::Escape)
                                                && ev.modifiers.is_empty()
                                            {
                                                TerminalDock(&c_esc).finish_terminal_rename(false);
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                            }
                                        },
                                    )
                                    DialogFooter {
                                        DialogActions(
                                            primary_label = i18n::text("rename-confirm"),
                                            cancel_label = i18n::text("operation-cancel"),
                                            on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                                                let dock = TerminalDock(&c_actions);
                                                match decision {
                                                    DialogDecision::Confirm => {
                                                        dock.finish_terminal_rename(true);
                                                    }
                                                    DialogDecision::Cancel | DialogDecision::Dismiss => {
                                                        dock.finish_terminal_rename(false);
                                                    }
                                                }
                                            }),
                                        )
                                    }
                                }
                            })
                        }
                    }
                }
            }}
        }
    })
}
