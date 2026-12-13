//! Main 3-column GDS Calendar workspace page with orthogonal 3x2 responsive layout and live i18n.

mod keyboard;
mod toolbar;

use chrono::Datelike as _;
use gds::{
    app::Gds,
    i18n::{Language, text_untracked as text},
    ui::{
        FrameFooterProps, FrameProps, FrameToolbarProps, FrameWorkspaceProps, IconButtonProps,
        IconName, Shortcut,
        about::{AboutDialogProps, Application},
        button::{ButtonProps, ButtonSize, ButtonVariant},
        drag::{self, ExternalFileDrop, FileDropBehavior, FileDropOptions, FileDropTarget},
        field::InputFieldProps,
        frame::WindowDragAreaProps,
        keytips::KeytipHostProps,
        notifications::NotificationHostProps,
        settings::{SettingsFooterProps, SubpageToolbarTitleProps},
        sidebar::{SidebarState, use_sidebar_presentation},
        window::{HeightTier, WidthTier},
    },
};
use toolbar::{calendar_app_menu, main_toolbar, sidebar_toggle_btn};
use zgui::{
    include_css,
    prelude::*,
    reactive::RenderEffect,
    view,
    view::{Scoped, install_stylesheet},
};
use zgui_ui_primitives::Binding;

use crate::{
    features::workspace_state::{CalendarController, CalendarView, Subpage},
    shared::{
        styles,
        time::{format_date_long, short_tz_label},
    },
    widgets::{
        agenda_view::AgendaViewProps,
        calendar_dialog::{GoToDateDialogProps, ImportIcsDialogProps, NewCalendarDialogProps},
        context_menu::CalendarContextMenuProps,
        event_dialog::{
            DeleteEventDialogProps, EventEditorDialogProps, RescheduleRecurringDialogProps,
        },
        inspector::{EventInspectorDialogProps, EventInspectorPaneProps},
        month_view::MonthViewProps,
        quick_add::QuickAddBarProps,
        quick_peek::QuickPeekPopoverProps,
        settings::SettingsView,
        shortcuts::ShortcutsPageProps,
        sidebar_pane::CalendarSidebarProps,
        tasks_view::TasksViewProps,
        timeline_view::{DayViewProps, WeekViewProps},
        year_view::YearViewProps,
    },
};

const SHEET: &str = "gds-calendar-workspace";
const CSS: &str = include_css!("workspace/workspace.css");

pub fn mount(controller: CalendarController) -> AnyView {
    styles::install();
    install_stylesheet(SHEET, CSS);

    AnyView::new(view! {
        for lang in move || [Gds::current().i18n().language()], key = |l: &Language| *l {
            {Scoped::new(move || {
                let _ = lang;
                if let Some(window) = try_use_window() {
                    window.set_title(text("cal-title"));
                }
                mount_workspace(controller)
            })}
        }
    })
}

#[allow(clippy::too_many_lines)]
fn mount_workspace(controller: CalendarController) -> AnyView {
    let win_size = try_use_window().map(|w| w.size());
    let width = Signal::derive_local(move || {
        win_size.map_or(gds::ui::window::INITIAL_WIDTH, |s| s.get().width.0)
    });
    let height = Signal::derive_local(move || {
        win_size.map_or(gds::ui::window::INITIAL_HEIGHT, |s| s.get().height.0)
    });

    let width_tier = Signal::derive_local(move || WidthTier::from_width(width.get()));
    let height_tier = Signal::derive_local(move || HeightTier::from_height(height.get()));
    let is_wide = Signal::derive_local(move || width_tier.get() == WidthTier::Wide);
    let is_micro = Signal::derive_local(move || width_tier.get() == WidthTier::Micro);
    let is_micro_height = Signal::derive_local(move || height_tier.get() == HeightTier::Micro);
    let narrow_inspector = Signal::derive_local(move || !is_wide.get());

    let sidebar_choice = RwSignal::new_local(controller.prefs.snapshot().sidebar_collapsed);
    let sidebar_collapsed = Signal::derive_local(move || {
        is_micro.get()
            || sidebar_choice
                .get()
                .unwrap_or(width_tier.get() != WidthTier::Wide)
    });
    let presentation = use_sidebar_presentation(Signal::derive_local(move || {
        SidebarState::from_collapsed(sidebar_collapsed.get())
    }));
    let sidebar_width = Signal::derive_local(move || presentation.get().width());

    let inspector_open = RwSignal::new_local(controller.prefs.snapshot().inspector_open);
    let show_inspector_pane = Signal::derive_local(move || {
        is_wide.get()
            && inspector_open.get()
            && controller.subpage.get().is_none()
            && controller.view.get() != CalendarView::Year
    });

    let any_modal_open = Signal::derive_local(move || {
        controller.editor_open.get()
            || controller.delete_open.get()
            || controller.new_calendar_open.get()
            || controller.import_open.get()
            || controller.go_to_date_open.get()
            || controller.reschedule_open.get()
            || controller.about_open.get()
            || controller.inspector_modal_open.get()
    });

    let toggle_sidebar = move || {
        if !is_micro.get_untracked() {
            let next = !sidebar_collapsed.get_untracked();
            sidebar_choice.set(Some(next));
            controller.prefs.edit(|p| p.sidebar_collapsed = Some(next));
        }
    };

    let toggle_inspector = move || {
        if is_wide.get_untracked() && controller.view.get_untracked() != CalendarView::Year {
            let next = !inspector_open.get_untracked();
            inspector_open.set(next);
            controller.prefs.edit(|p| p.inspector_open = next);
        } else {
            let next = !controller.inspector_modal_open.get_untracked();
            if next {
                gds::app::ui::dismiss_transients();
                controller
                    .inspector_modal_gen
                    .update(|g| *g = g.wrapping_add(1));
            }
            controller.inspector_modal_open.set(next);
        }
    };

    let settings_view = SettingsView::new(controller);
    let settings_for_sidebar = settings_view.clone();
    let settings_for_content = settings_view.clone();

    let composing = RwSignal::new_local(false);
    let root_ref = NodeRef::new();
    let focus_root = RenderEffect::new(move |prev: Option<bool>| {
        let ready = root_ref.get().is_some();
        if ready && prev != Some(true) {
            root_ref.focus();
        }
        ready
    });
    on_cleanup_local(move || drop(focus_root));

    let leading_menu = AnyView::new(view! {
        for in_sub in move || [controller.subpage.get().is_some()], key = |b: &bool| *b {
            {Scoped::new(move || {
                if in_sub {
                    AnyView::new(view! {
                        IconButton(
                            icon = IconName::ArrowLeft,
                            label = text("cal-back"),
                            on:click = move |_| controller.subpage.set(None),
                        )
                    })
                } else {
                    calendar_app_menu(controller)
                }
            })}
        }
    });

    let toolbar_controls = AnyView::new(view! {
        for sub in move || [controller.subpage.get()], key = |s: &Option<Subpage>| *s {
            {Scoped::new(move || match sub {
                Some(Subpage::Settings) => AnyView::new(view! {
                    row(class = "cal-toolbar") {
                        {sidebar_toggle_btn(is_micro, toggle_sidebar)}
                        SubpageToolbarTitle(label = Signal::derive_local(|| text("cal-settings")))
                        WindowDragArea(class = "cal-toolbar__spacer") {}
                    }
                }),
                Some(Subpage::Shortcuts) => AnyView::new(view! {
                    row(class = "cal-toolbar") {
                        {sidebar_toggle_btn(is_micro, toggle_sidebar)}
                        SubpageToolbarTitle(label = Signal::derive_local(|| text("cal-shortcuts")))
                        WindowDragArea(class = "cal-toolbar__spacer") {}
                    }
                }),
                Some(Subpage::Tasks) => AnyView::new(view! {
                    row(class = "cal-toolbar") {
                        {sidebar_toggle_btn(is_micro, toggle_sidebar)}
                        SubpageToolbarTitle(label = Signal::derive_local(|| text("cal-tasks")))
                        WindowDragArea(class = "cal-toolbar__spacer") {}
                    }
                }),
                None => main_toolbar(
                    controller,
                    is_wide,
                    is_micro,
                    inspector_open,
                    toggle_sidebar,
                    toggle_inspector,
                ),
            })}
        }
    });

    let sidebar_slot = AnyView::new(view! {
        for sub in move || [controller.subpage.get()], key = |s: &Option<Subpage>| *s {
            {Scoped::new({
                let settings_nav = settings_for_sidebar.clone();
                move || match sub {
                    Some(Subpage::Settings) => settings_nav.navigation(presentation),
                    Some(Subpage::Shortcuts | Subpage::Tasks) | None => AnyView::new(view! {
                        CalendarSidebar(
                            controller = controller,
                            presentation = presentation,
                            compact_height = is_micro_height,
                        )
                    }),
                }
            })}
        }
    });

    let sidebar_footer = AnyView::new(view! {
        {move || {
            if presentation.get().width() < 150.0 {
                AnyView::new(())
            } else {
                let count = controller.collections().len();
                AnyView::new(view! {
                    text(class = "cal-footer-side cal-tabular") {
                        {format!("{count} {}", text("cal-footer-vdir"))}
                    }
                })
            }
        }}
    });

    let footer_status = AnyView::new(view! {
        {move || match controller.subpage.get() {
            Some(Subpage::Settings) => AnyView::new(view! {
                SettingsFooter(label = Signal::derive_local(|| text("cal-settings-saved")))
            }),
            Some(Subpage::Shortcuts) => AnyView::new(view! {
                SettingsFooter(label = Signal::derive_local(|| text("cal-shortcuts")))
            }),
            Some(Subpage::Tasks) => AnyView::new(view! {
                SettingsFooter(label = Signal::derive_local(move || {
                    format!("{} · {}", text("cal-tasks"), controller.vdir_root_display())
                }))
            }),
            None => {
                let msg = controller.status_text.get();
                let line = if !msg.is_empty() {
                    msg
                } else {
                    let anchor = controller.anchor_date.get();
                    let tz = short_tz_label(controller.display_zone());
                    format!(
                        "{} · W{:02} · {tz}",
                        format_date_long(anchor),
                        anchor.iso_week().week()
                    )
                };
                AnyView::new(view! {
                    text(class = "cal-footer-status cal-tabular", a11y:role = Role::Status) { {line} }
                })
            }
        }}
    });

    let footer_controls = AnyView::new(view! {
        row(class = "cal-footer-controls") {
            Button(
                variant = ButtonVariant::Ghost,
                size = ButtonSize::Xs,
                icon = IconName::BookOpen,
                shortcut = Shortcut::parse("F1"),
                on:click = move |_| {
                    controller.subpage.update(|s| {
                        *s = if *s == Some(Subpage::Shortcuts) {
                            None
                        } else {
                            Some(Subpage::Shortcuts)
                        };
                    });
                },
            ) { {move || text("cal-footer-shortcuts")} }
        }
    });

    let file_drops = drag::file_drop_target_attrs(FileDropTarget {
        active: Signal::stored_local(false),
        options: FileDropOptions::copy_only(),
        evaluate: Some(std::rc::Rc::new(|drop_ev| {
            let accepts = drop_ev.paths.iter().any(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ics"))
            }) || drop_ev.mime_types.iter().any(|m| {
                m.eq_ignore_ascii_case("text/calendar") || m.eq_ignore_ascii_case("text/uri-list")
            });
            if accepts {
                FileDropBehavior::Accept
            } else {
                FileDropBehavior::Reject
            }
        })),
        on_hover_change: None,
        on_reject: None,
        on_drop: Some(UnsyncCallback::new(move |drop: ExternalFileDrop| {
            let mut opened = false;
            for path in drop.paths {
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ics"))
                {
                    controller.open_ics_path(&path);
                    opened = true;
                    break;
                }
            }
            if let Some(handle) = drop.handle {
                if opened {
                    handle.complete();
                } else {
                    handle.reject();
                }
            }
        })),
    });

    let search_binding = Binding::controlled(
        Signal::derive_local(move || controller.search_query.get()),
        move |v: String| controller.search_query.set(v),
    );

    AnyView::new(view! {
        box(
            class = "cal-shell",
            class:cal-modal-open = move || any_modal_open.get(),
        ) {
            KeytipHost {
                NotificationHost {
                    Frame(sidebar_width = sidebar_width) {
                        column(
                            node_ref = root_ref,
                            tabindex = Focus::Programmatic,
                            class = "cal-window",
                            on:ime_preedit:capture = move |ev: &mut EventCx<'_, events::ImePreedit>| {
                                if let zgui::vocab::ImeEvent::Preedit { text, .. } = &**ev {
                                    composing.set(!text.is_empty());
                                }
                            },
                            on:ime_commit:capture = move |_| composing.set(false),
                            on:ime_end:capture = move |_| composing.set(false),
                            on:focus_out = move |_| composing.set(false),
                            on:key_down = move |ev| {
                                keyboard::handle_key_down(
                                    controller,
                                    ev,
                                    toggle_sidebar,
                                    toggle_inspector,
                                    composing.get_untracked(),
                                );
                            },
                        ) {
                            FrameToolbar(menu = leading_menu, controls = toolbar_controls)
                            FrameWorkspace(sidebar = sidebar_slot) {
                                {move || match controller.subpage.get() {
                                    Some(Subpage::Settings) => settings_for_content.content(),
                                    Some(Subpage::Shortcuts) => AnyView::new(view! { ShortcutsPage() }),
                                    Some(Subpage::Tasks) => AnyView::new(view! { TasksView(controller = controller) }),
                                    None => AnyView::new(view! {
                                        row(class = "cal-workspace-body", {..file_drops.clone()}) {
                                            column(class = "cal-center") {
                                                // Inline Search Bar (Ctrl+F)
                                                {move || {
                                                    if !controller.search_open.get() {
                                                        return AnyView::new(());
                                                    }
                                                    AnyView::new(view! {
                                                        row(class = "cal-search-bar") {
                                                            InputField(
                                                                class = "cal-search-input",
                                                                value = search_binding,
                                                                compact = true,
                                                                clearable = true,
                                                                leading_icon = IconName::Search,
                                                                placeholder = Signal::derive_local(|| text("cal-search-placeholder")),
                                                                label = Signal::derive_local(|| text("cal-search")),
                                                                on_clear = UnsyncCallback::new(move |()| {
                                                                    controller.search_query.set(String::new());
                                                                }),
                                                            )
                                                            IconButton(
                                                                icon = IconName::X,
                                                                size = ButtonSize::IconSm,
                                                                label = text("cal-close-search"),
                                                                on:click = move |_| {
                                                                    controller.search_query.set(String::new());
                                                                    controller.search_open.set(false);
                                                                },
                                                            )
                                                        }
                                                    })
                                                }}

                                                // Inline Quick-Add Bar (Ctrl+K / /)
                                                QuickAddBar(controller = controller)

                                                // Active Calendar View (Month | Week | Day | Agenda | Year)
                                                box(class = "cal-view-stage") {
                                                    for active_view in move || [controller.view.get()], key = |v: &CalendarView| *v {
                                                        {Scoped::new(move || match active_view {
                                                            CalendarView::Month => AnyView::new(view! {
                                                                MonthView(controller = controller, narrow_inspector = narrow_inspector)
                                                            }),
                                                            CalendarView::Week => AnyView::new(view! {
                                                                WeekView(controller = controller, narrow_inspector = narrow_inspector)
                                                            }),
                                                            CalendarView::Day => AnyView::new(view! {
                                                                DayView(controller = controller, narrow_inspector = narrow_inspector)
                                                            }),
                                                            CalendarView::Agenda => AnyView::new(view! {
                                                                AgendaView(controller = controller, narrow_inspector = narrow_inspector)
                                                            }),
                                                            CalendarView::Year => AnyView::new(view! {
                                                                YearView(controller = controller, width_tier = width_tier)
                                                            }),
                                                        })}
                                                    }
                                                }
                                            }

                                            // Right 280px Fixed No-Shock Inspector Pane (Wide viewport only, hidden in Year heatmap)
                                            {move || {
                                                if show_inspector_pane.get() {
                                                    AnyView::new(view! {
                                                        EventInspectorPane(controller = controller)
                                                    })
                                                } else {
                                                    AnyView::new(())
                                                }
                                            }}
                                        }
                                    }),
                                }}
                            }
                            FrameFooter(
                                sidebar_status = sidebar_footer,
                                status = footer_status,
                                controls = footer_controls,
                            )
                        }
                    }

                    // Canonical right-click PointMenu & Space Quick-Peek Popover
                    CalendarContextMenu(controller = controller)
                    QuickPeekPopover(controller = controller)

                    // Modals (all mounted via GDS ModalDialog / ConfirmDialog)
                    EventEditorDialog(controller = controller)
                    DeleteEventDialog(controller = controller)
                    RescheduleRecurringDialog(controller = controller)
                    NewCalendarDialog(controller = controller)
                    GoToDateDialog(controller = controller)
                    ImportIcsDialog(controller = controller)
                    EventInspectorDialog(controller = controller)
                    AboutDialog(
                        open = controller.about_open,
                        application = Application::cargo("calendar"),
                    )
                }
            }
        }
    })
}
