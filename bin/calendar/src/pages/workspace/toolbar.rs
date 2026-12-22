//! Main toolbar, sidebar toggle button, and application menu for [`super::mount`].

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps, SegmentedControlProps, SegmentedOption,
        SegmentedSize, Shortcut,
        about::Application,
        button::{ApplicationMenuButtonProps, ButtonProps, ButtonSize, ButtonVariant},
        frame::WindowDragAreaProps,
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        tooltip::HintTooltipProps,
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback, view, vocab::Role};
use zgui_ui_primitives::{Align, Placement, Side};

use crate::{
    entities::WeekTimeline,
    features::workspace_state::{CalendarController, CalendarView, Subpage},
    shared::time::{day_heading, is_zh, month_heading, week_heading, year_heading},
};

pub(super) fn sidebar_toggle_btn(
    is_micro: Signal<bool, LocalStorage>,
    toggle: impl Fn() + Copy + 'static,
) -> AnyView {
    AnyView::new(view! {
        box(class:cal-hidden = move || is_micro.get()) {
            IconButton(
                icon = IconName::PanelLeft,
                label = text("cal-sidebar-toggle"),
                shortcut = Shortcut::parse("Ctrl+B"),
                on:click = move |_| toggle(),
            )
        }
    })
}

#[allow(clippy::too_many_lines)]
pub(super) fn main_toolbar(
    controller: CalendarController,
    _is_wide: Signal<bool, LocalStorage>,
    is_micro: Signal<bool, LocalStorage>,
    right_pane_open: Signal<bool, LocalStorage>,
    toggle_sidebar: impl Fn() + Copy + 'static,
    toggle_right_pane: impl Fn() + Copy + 'static,
) -> AnyView {
    let heading = Signal::derive_local(move || {
        let anchor = controller.anchor_date.get();
        match controller.view.get() {
            CalendarView::Month => month_heading(anchor),
            CalendarView::Week => {
                let win = WeekTimeline::window(anchor, controller.week_start());
                week_heading(win.start)
            }
            CalendarView::Day => day_heading(anchor),
            CalendarView::Agenda => month_heading(anchor),
            CalendarView::Year => year_heading(anchor),
        }
    });

    let period_tooltip = Signal::derive_local(move || match controller.view.get() {
        CalendarView::Year => text("cal-goto-year-tooltip"),
        CalendarView::Month => text("cal-goto-month-tooltip"),
        CalendarView::Week => text("cal-goto-week-tooltip"),
        CalendarView::Day | CalendarView::Agenda => text("cal-goto-day-tooltip"),
    });

    let return_label = Signal::derive_local(move || match controller.view.get() {
        CalendarView::Year => text("cal-return-this-year"),
        CalendarView::Month => text("cal-return-this-month"),
        CalendarView::Week => text("cal-return-this-week"),
        CalendarView::Day | CalendarView::Agenda => text("cal-return-today"),
    });

    let view_options = Signal::derive_local(move || {
        let micro = is_micro.get();
        let zh = is_zh();
        CalendarView::ALL
            .into_iter()
            .map(|v| {
                let label = if micro {
                    if zh {
                        match v {
                            CalendarView::Month => "月".to_owned(),
                            CalendarView::Week => "周".to_owned(),
                            CalendarView::Day => "日".to_owned(),
                            CalendarView::Agenda => "程".to_owned(),
                            CalendarView::Year => "年".to_owned(),
                        }
                    } else {
                        match v {
                            CalendarView::Month => "M".to_owned(),
                            CalendarView::Week => "W".to_owned(),
                            CalendarView::Day => "D".to_owned(),
                            CalendarView::Agenda => "A".to_owned(),
                            CalendarView::Year => "Y".to_owned(),
                        }
                    }
                } else {
                    text(v.label_key())
                };
                SegmentedOption::new(v.as_str(), label)
            })
            .collect::<Vec<_>>()
    });

    let view_value = Signal::derive_local(move || controller.view.get().as_str().to_owned());

    AnyView::new(view! {
        row(class = "cal-toolbar") {
            {sidebar_toggle_btn(is_micro, toggle_sidebar)}

            row(class = "cal-toolbar__time-nav") {
                IconButton(
                    icon = IconName::ArrowLeft,
                    size = ButtonSize::IconSm,
                    label = text("cal-prev"),
                    shortcut = Shortcut::parse("Alt+Left"),
                    on:click = move |_| controller.navigate(false),
                )

                box(
                    class = "cal-toolbar__heading-group",
                    class:cal-hidden = move || is_micro.get(),
                ) {
                    {move || {
                        let tip = period_tooltip.get();
                        let tip_sig = Signal::stored_local(tip.clone());
                        AnyView::new(view! {
                            HintTooltip(text = tip_sig) {
                                row(
                                    class = "cal-toolbar__heading-btn",
                                    a11y:role = Role::Button,
                                    a11y:label = tip,
                                    on:click = move |_| controller.open_go_to_date(),
                                ) {
                                    text(class = "cal-toolbar__heading cal-tabular") {
                                        {move || heading.get()}
                                    }
                                    Icon(
                                        name = IconName::ChevronDown,
                                        size = 12.0,
                                        class = "cal-toolbar__heading-chevron",
                                    )
                                }
                            }
                        })
                    }}
                }

                IconButton(
                    icon = IconName::ArrowRight,
                    size = ButtonSize::IconSm,
                    label = text("cal-next"),
                    shortcut = Shortcut::parse("Alt+Right"),
                    on:click = move |_| controller.navigate(true),
                )

                box(
                    class:cal-hidden = move || {
                        is_micro.get() || controller.is_anchor_in_current_period()
                    },
                ) {
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        class = "cal-toolbar__return-btn",
                        tooltip = Signal::derive_local(|| text("cal-today-tooltip")),
                        on:click = move |_| controller.go_today(),
                    ) { {move || return_label.get()} }
                }
            }

            WindowDragArea(class = "cal-toolbar__spacer") {}

            SegmentedControl(
                options = view_options,
                value = view_value,
                size = SegmentedSize::Sm,
                label = Signal::derive_local(|| text("cal-title")),
                on_change = UnsyncCallback::new(move |val: String| {
                    if let Some(v) = CalendarView::from_str_opt(&val) {
                        controller.set_view(v);
                    }
                }),
            )

            row(class = "cal-toolbar__actions") {
                IconButton(
                    icon = IconName::PanelRight,
                    size = ButtonSize::Icon,
                    label = text("cal-rpane-toggle"),
                    shortcut = Shortcut::parse("Ctrl+P"),
                    toggled = right_pane_open,
                    on:click = move |_| toggle_right_pane(),
                )
            }
        }
    })
}

pub(super) fn calendar_app_menu(controller: CalendarController) -> AnyView {
    let open = RwSignal::new_local(false);
    let anchor = NodeRef::new();

    let after = move |action: fn(CalendarController)| {
        UnsyncCallback::new(move |()| {
            open.set(false);
            action(controller);
        })
    };

    let entries = move || {
        let mut model = MenuModel::new();
        model.item(
            text("cal-cp-menu-label"),
            Some(IconName::Sparkles),
            Shortcut::parse("Ctrl+K"),
            false,
            false,
            after(|c| c.toggle_command_palette()),
        );
        model.item(
            text("cal-search"),
            Some(IconName::Search),
            Shortcut::parse("Ctrl+F"),
            false,
            false,
            after(|c| c.search_open.update(|v| *v = !*v)),
        );
        model.item(
            text("cal-sync-now"),
            Some(IconName::RefreshCw),
            Shortcut::parse("Ctrl+R"),
            false,
            false,
            after(|c| c.start_caldav_sync()),
        );
        model.separator();
        model.item(
            text("cal-new-calendar"),
            Some(IconName::FolderPlus),
            None,
            false,
            false,
            after(|c| {
                gds::app::ui::dismiss_transients();
                c.new_calendar_gen.update(|g| *g = g.wrapping_add(1));
                c.new_calendar_open.set(true);
            }),
        );
        model.item(
            text("cal-import-ics"),
            Some(IconName::Upload),
            Shortcut::parse("Ctrl+I"),
            false,
            false,
            after(|c| c.open_import_file_picker()),
        );
        model.separator();
        model.item(
            text("cal-settings"),
            Some(IconName::Settings),
            Shortcut::parse("Ctrl+,"),
            false,
            false,
            after(|c| c.subpage.set(Some(Subpage::Settings))),
        );
        model.item(
            text("cal-shortcuts"),
            Some(IconName::BookOpen),
            Shortcut::parse("F1"),
            false,
            false,
            after(|c| c.subpage.set(Some(Subpage::Shortcuts))),
        );
        if gds::ui::logs::is_enabled() {
            model.item(
                gds::i18n::text_untracked("logs-title"),
                Some(IconName::List),
                Shortcut::parse("Ctrl+Shift+L"),
                false,
                false,
                UnsyncCallback::new(move |()| {
                    open.set(false);
                    gds::ui::logs::open();
                }),
            );
        }
        model.item(
            text("cal-about"),
            Some(IconName::Info),
            None,
            false,
            false,
            after(|c| {
                gds::app::ui::dismiss_transients();
                c.about_open.set(true);
            }),
        );
        render_entries(model.entries)
    };

    AnyView::new(view! {
        box {
            ApplicationMenuButton(
                node_ref = anchor,
                application = Application::try_cargo("gds-calendar"),
                label = Signal::derive_local(|| text("cal-app-menu")),
                active = Signal::derive_local(move || open.get()),
                on:click = move |_| open.update(|v| *v = !*v),
            ) {}
            AnchoredMenu(
                anchor = anchor,
                open = open,
                placement = Placement::new(Side::Bottom, Align::Start),
            ) {
                {entries}
            }
        }
    })
}
