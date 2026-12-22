//! Secondary modals: New Calendar collection, `.ics` Import Preview, and view-aware Period Picker (`G`).

use std::collections::HashSet;

use chrono::{Datelike as _, Duration, NaiveDate};
use gds::{
    i18n::text_untracked as text,
    ui::{
        ColorSwatchGroupProps, ColorSwatchOption, FormFieldProps, IconName, RgbColor,
        SelectFieldProps, SelectOption, TagProps, TagSize, TagTone,
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
        field::{
            InputFieldProps, MiniCalendarProps, MonthPickerProps, WeekStartDay, YearPickerProps,
        },
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    view::install_stylesheet,
    vocab::{Key, NamedKey, Role},
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{CalendarId, MonthGrid, PaletteRole, WeekStart},
    features::{
        formatting::{PRESET_COLORS, accent_css, format_span_summary},
        workspace_state::{CalendarController, CalendarView},
    },
    shared::time::{
        days_in_month, format_date_full, format_date_input, format_event_count, is_zh,
        month_heading, parse_date_input, shift_months, year_heading,
    },
};

const SHEET: &str = "gds-calendar-aux-dialogs";
const CSS: &str = include_css!("calendar_dialog.css");

fn clamped_date(year: i32, month: u32, preferred_day: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, preferred_day.min(days_in_month(year, month)))
}

fn parse_period_input(raw: &str, view: CalendarView, anchor: NaiveDate) -> Option<NaiveDate> {
    let clean = raw.trim();
    match view {
        CalendarView::Year => {
            if clean.len() == 4
                && clean.bytes().all(|b| b.is_ascii_digit())
                && let Ok(year) = clean.parse::<i32>()
                && (1900..=2100).contains(&year)
            {
                return clamped_date(year, anchor.month(), anchor.day());
            }
            parse_date_input(clean)
        }
        CalendarView::Month => {
            if let Some((y_s, m_s)) = clean.split_once('-')
                && !m_s.contains('-')
                && y_s.len() == 4
                && (1..=2).contains(&m_s.len())
                && let (Ok(year), Ok(month)) = (y_s.parse::<i32>(), m_s.parse::<u32>())
                && (1900..=2100).contains(&year)
                && (1..=12).contains(&month)
            {
                return clamped_date(year, month, anchor.day());
            }
            parse_date_input(clean)
        }
        CalendarView::Week | CalendarView::Day | CalendarView::Agenda => parse_date_input(clean),
    }
}

fn next_monday(base: NaiveDate) -> NaiveDate {
    let days = 7 - i64::from(base.weekday().num_days_from_monday());
    base + Duration::days(days)
}

#[component]
pub fn NewCalendarDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let name = RwSignal::new_local(String::new());
    let selected_role = RwSignal::new_local(PaletteRole::Purple);

    let reset_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (
            controller.new_calendar_open.get(),
            controller.new_calendar_gen.get(),
        );
        if state.0 && prev != Some(state) {
            name.set(String::new());
            selected_role.set(PaletteRole::Purple);
        }
        state
    });
    on_cleanup_local(move || drop(reset_fx));

    let disabled = Signal::derive_local(move || name.with(|n| n.trim().is_empty()));
    let name_bind = Binding::controlled(
        Signal::derive_local(move || name.get()),
        move |v: String| name.set(v),
    );

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm {
            let role = selected_role.get_untracked();
            let rgb = PRESET_COLORS
                .iter()
                .find(|(r, _, _)| *r == role)
                .map(|(_, _, rgb)| *rgb)
                .unwrap_or_else(|| role.reference());
            controller.create_calendar(name.get_untracked(), role, rgb);
        }
    });

    view! {
        ModalDialog(
            open = controller.new_calendar_open,
            size = DialogSize::Sm,
            generation = controller.new_calendar_gen,
            disabled = disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-new-calendar")} }
                DialogDescription { {move || text("cal-new-calendar-desc")} }
            }
            column(class = "cal-aux-body") {
                FormField(
                    label = Signal::derive_local(|| text("cal-calendar-name")),
                    required = true,
                ) {
                    InputField(
                        value = name_bind,
                        compact = true,
                        placeholder = Signal::derive_local(|| text("cal-calendar-name-ph")),
                        label = Signal::derive_local(|| text("cal-calendar-name")),
                    )
                }
                FormField(label = Signal::derive_local(|| text("cal-calendar-color"))) {
                    ColorSwatchGroup(
                        value = Binding::controlled(
                            Signal::derive_local(move || {
                                let role = selected_role.get();
                                let rgb = PRESET_COLORS
                                    .iter()
                                    .find(|(r, _, _)| *r == role)
                                    .map(|(_, _, rgb)| *rgb)
                                    .unwrap_or_else(|| role.reference());
                                RgbColor::new(rgb.r, rgb.g, rgb.b)
                            }),
                            move |rgb: RgbColor| {
                                if let Some(&(role, _, _)) = PRESET_COLORS
                                    .iter()
                                    .find(|(_, _, c)| c.r == rgb.r && c.g == rgb.g && c.b == rgb.b)
                                {
                                    selected_role.set(role);
                                }
                            },
                        ),
                        swatches = Signal::stored_local(
                            PRESET_COLORS
                                .iter()
                                .map(|&(_, label, rgb)| {
                                    ColorSwatchOption::new(RgbColor::new(rgb.r, rgb.g, rgb.b), label)
                                })
                                .collect::<Vec<_>>(),
                        ),
                    )
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-create")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                    disabled = disabled,
                )
            }
        }
    }
}

fn quick_chip(
    label: String,
    target_label: String,
    primary: bool,
    on_click: UnsyncCallback<()>,
) -> AnyView {
    AnyView::new(view! {
        row(
            class = "cal-goto-chip",
            class:cal-goto-chip-primary = primary,
            a11y:role = Role::Button,
            a11y:label = target_label,
            on:click = move |_| on_click.run(()),
        ) {
            text(class = "cal-goto-chip-text cal-tabular") { {label} }
        }
    })
}

fn build_period_chips(
    controller: CalendarController,
    input_val: RwSignal<String, LocalStorage>,
    jump_today: UnsyncCallback<()>,
) -> Vec<AnyView> {
    let base = controller.today();
    let preview_chip = move |label: String, target: NaiveDate| {
        let a11y = format!("{label} ({})", format_date_input(target));
        quick_chip(
            label,
            a11y,
            false,
            UnsyncCallback::new(move |()| {
                input_val.set(format_date_input(target));
                controller
                    .mini_month
                    .set(target.with_day(1).unwrap_or(target));
            }),
        )
    };
    let anchor_chip = move |key: &str, suffix: String| {
        let label = text(key);
        let a11y = format!("{label} ({suffix})");
        quick_chip(label, a11y, true, jump_today)
    };
    match controller.view.get() {
        CalendarView::Year => vec![anchor_chip("cal-this-year", base.year().to_string())],
        CalendarView::Month => vec![anchor_chip("cal-this-month", month_heading(base))],
        CalendarView::Week => {
            let plus_wk = if is_zh() { "+1 周" } else { "+1 Week" };
            vec![
                anchor_chip("cal-this-week", format_date_input(base)),
                preview_chip(plus_wk.to_owned(), base + Duration::days(7)),
                preview_chip(text("cal-goto-plus-month"), shift_months(base, 1)),
            ]
        }
        CalendarView::Day | CalendarView::Agenda => vec![
            anchor_chip("cal-today", format_date_input(base)),
            preview_chip(text("cal-goto-tomorrow"), base + Duration::days(1)),
            preview_chip(text("cal-goto-next-mon"), next_monday(base)),
            preview_chip(text("cal-goto-plus-month"), shift_months(base, 1)),
        ],
    }
}

#[component]
pub fn GoToDateDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let input_val = RwSignal::new_local(String::new());
    let decade_base = RwSignal::new_local(2021i32);
    let picker_year = RwSignal::new_local(2026i32);

    let sync_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (
            controller.go_to_date_open.get(),
            controller.go_to_date_gen.get(),
        );
        if state.0 && prev != Some(state) {
            let anchor = controller.anchor_date.get_untracked();
            let initial_input = match controller.view.get_untracked() {
                CalendarView::Year => format!("{}", anchor.year()),
                CalendarView::Month => format!("{:04}-{:02}", anchor.year(), anchor.month()),
                CalendarView::Week | CalendarView::Day | CalendarView::Agenda => {
                    format_date_input(anchor)
                }
            };
            input_val.set(initial_input);
            picker_year.set(anchor.year());
            decade_base.set(anchor.year() - 5);
            controller
                .mini_month
                .set(anchor.with_day(1).unwrap_or(anchor));
        }
        state
    });
    on_cleanup_local(move || drop(sync_fx));

    let parsed = Signal::derive_local(move || {
        parse_period_input(
            &input_val.get(),
            controller.view.get(),
            controller.anchor_date.get(),
        )
    });
    let disabled = Signal::derive_local(move || parsed.get().is_none());

    let dialog_title = Signal::derive_local(move || match controller.view.get() {
        CalendarView::Year => text("cal-goto-year-title"),
        CalendarView::Month => text("cal-goto-month-title"),
        CalendarView::Week => text("cal-goto-week-title"),
        CalendarView::Day | CalendarView::Agenda => text("cal-goto-title"),
    });
    let dialog_desc = Signal::derive_local(move || match controller.view.get() {
        CalendarView::Year => text("cal-goto-year-desc"),
        CalendarView::Month => text("cal-goto-month-desc"),
        CalendarView::Week => text("cal-goto-week-desc"),
        CalendarView::Day | CalendarView::Agenda => text("cal-goto-desc"),
    });
    let input_placeholder = Signal::derive_local(move || match controller.view.get() {
        CalendarView::Year => "YYYY / YYYY-MM-DD".to_owned(),
        CalendarView::Month => "YYYY-MM / YYYY-MM-DD".to_owned(),
        CalendarView::Week | CalendarView::Day | CalendarView::Agenda => {
            text("cal-goto-placeholder")
        }
    });

    let date_bind = Binding::controlled(
        Signal::derive_local(move || input_val.get()),
        move |v: String| input_val.set(v),
    );

    let commit_jump = move || {
        if let Some(date) = parse_period_input(
            &input_val.get_untracked(),
            controller.view.get_untracked(),
            controller.anchor_date.get_untracked(),
        ) {
            controller.go_to_date_open.set(false);
            controller.subpage.set(None);
            controller.select_date(date);
            controller.status_text.set(format_date_full(date));
        }
    };

    let jump_today = UnsyncCallback::new(move |()| {
        controller.go_to_date_open.set(false);
        controller.go_today();
    });

    let on_pick = UnsyncCallback::new(move |d: NaiveDate| {
        controller.go_to_date_open.set(false);
        controller.subpage.set(None);
        controller.select_date(d);
        controller.status_text.set(format_date_full(d));
    });

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm {
            commit_jump();
        }
    });

    let decade_bind = Binding::controlled(
        Signal::derive_local(move || decade_base.get()),
        move |next: i32| decade_base.set(next),
    );
    let year_bind = Binding::controlled(
        Signal::derive_local(move || picker_year.get()),
        move |next: i32| picker_year.set(next),
    );
    let mini_month_bind = Binding::controlled(
        Signal::derive_local(move || controller.mini_month.get()),
        move |next: NaiveDate| controller.mini_month.set(next),
    );
    let week_start_sig = Signal::derive_local(move || match controller.week_start() {
        WeekStart::Monday => WeekStartDay::Monday,
        WeekStart::Sunday => WeekStartDay::Sunday,
    });
    let marked_dates = Signal::derive_local(move || {
        let month = controller.mini_month.get();
        let ws = controller.week_start();
        let today = controller.today();
        let window = MonthGrid::window(month, ws);
        let occs = controller.occurrences_in(window);
        let grid = MonthGrid::build(&occs, month, ws, today);
        grid.weeks
            .into_iter()
            .flat_map(|w| w.days.into_iter())
            .filter(|d| d.busy > 0)
            .map(|d| d.date)
            .collect::<HashSet<_>>()
    });
    let today_sig = Signal::derive_local(move || controller.today());
    let today_year_sig = Signal::derive_local(move || controller.today().year());
    let selected_year_sig = Signal::derive_local(move || Some(controller.anchor_date.get().year()));
    let selected_ym_sig = Signal::derive_local(move || {
        let a = controller.anchor_date.get();
        Some((a.year(), a.month()))
    });

    view! {
        ModalDialog(
            open = controller.go_to_date_open,
            size = DialogSize::Sm,
            generation = controller.go_to_date_gen,
            disabled = disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || dialog_title.get()} }
                DialogDescription { {move || dialog_desc.get()} }
            }
            column(class = "cal-aux-body") {
                {move || match controller.view.get() {
                    CalendarView::Year => AnyView::new(view! {
                        YearPicker(
                            decade_start = decade_bind,
                            selected = selected_year_sig,
                            today_year = today_year_sig,
                            on_select = UnsyncCallback::new(move |yr: i32| {
                                let anchor = controller.anchor_date.get_untracked();
                                let target = clamped_date(yr, anchor.month(), anchor.day()).unwrap_or(anchor);
                                on_pick.run(target);
                            }),
                        )
                    }),
                    CalendarView::Month => AnyView::new(view! {
                        MonthPicker(
                            year = year_bind,
                            selected = selected_ym_sig,
                            today = today_sig,
                            on_select = UnsyncCallback::new(move |(yr, mo): (i32, u32)| {
                                let anchor = controller.anchor_date.get_untracked();
                                let target = clamped_date(yr, mo, anchor.day()).unwrap_or(anchor);
                                on_pick.run(target);
                            }),
                        )
                    }),
                    CalendarView::Week => AnyView::new(view! {
                        MiniCalendar(
                            selected = Signal::derive_local(move || Some(controller.anchor_date.get())),
                            view_month = mini_month_bind,
                            today = today_sig,
                            week_start = week_start_sig,
                            show_week_numbers = true,
                            week_mode = true,
                            marked_dates = marked_dates,
                            on_select = on_pick,
                        )
                    }),
                    CalendarView::Day | CalendarView::Agenda => AnyView::new(view! {
                        MiniCalendar(
                            selected = Signal::derive_local(move || Some(controller.selected_date.get())),
                            view_month = mini_month_bind,
                            today = today_sig,
                            week_start = week_start_sig,
                            show_week_numbers = false,
                            week_mode = false,
                            marked_dates = marked_dates,
                            on_select = on_pick,
                        )
                    }),
                }}
                row(class = "cal-goto-chips") {
                    {move || build_period_chips(controller, input_val, jump_today)}
                }
                column(class = "cal-aux-field") {
                    InputField(
                        class = "cal-tabular",
                        value = date_bind,
                        compact = true,
                        leading_icon = IconName::Calendar,
                        placeholder = input_placeholder,
                        label = dialog_title,
                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                            if ev.key == Key::Named(NamedKey::Enter) {
                                ev.prevent_default();
                                ev.stop_propagation();
                                commit_jump();
                            }
                        },
                    )
                    box {
                        {move || match parsed.get() {
                            Some(d) => {
                                let preview = match controller.view.get() {
                                    CalendarView::Year => year_heading(d),
                                    CalendarView::Month => month_heading(d),
                                    CalendarView::Week
                                    | CalendarView::Day
                                    | CalendarView::Agenda => format_date_full(d),
                                };
                                AnyView::new(view! {
                                    text(class = "cal-goto-preview cal-tabular") { {preview} }
                                })
                            }
                            None => AnyView::new(view! {
                                text(class = "cal-goto-invalid") { {text("cal-goto-invalid")} }
                            }),
                        }}
                    }
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-goto-action")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                    disabled = disabled,
                )
            }
        }
    }
}

#[component]
pub fn ImportIcsDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let target_cal = RwSignal::new_local(String::new());
    let sync_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (controller.import_open.get(), controller.import_gen.get());
        if state.0
            && prev != Some(state)
            && let Some(preview) = controller.import_preview.get_untracked()
        {
            target_cal.set(preview.target_calendar.as_str().to_owned());
        }
        state
    });
    on_cleanup_local(move || drop(sync_fx));

    let cal_bind = Binding::controlled(
        Signal::derive_local(move || target_cal.get()),
        move |v: String| target_cal.set(v),
    );

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm {
            let target = target_cal
                .get_untracked()
                .parse::<CalendarId>()
                .unwrap_or_else(|_| controller.default_writable_calendar());
            controller.commit_import(target);
        }
    });

    view! {
        ModalDialog(
            open = controller.import_open,
            size = DialogSize::Md,
            generation = controller.import_gen,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-import-ics")} }
                DialogDescription {
                    {move || {
                        controller
                            .import_preview
                            .with(|p| {
                                p.as_ref()
                                    .map(|i| {
                                        format!(
                                            "{} · {}",
                                            i.source_label,
                                            format_event_count(i.document.events.len())
                                        )
                                    })
                                    .unwrap_or_default()
                            })
                    }}
                }
            }
            column(class = "cal-aux-body") {
                column(class = "cal-aux-field") {
                    text(class = "cal-aux-label") { {move || text("cal-import-into")} }
                    SelectField(
                        value = cal_bind,
                        compact = true,
                        options = Signal::derive_local(move || {
                            controller
                                .collections()
                                .into_iter()
                                .filter(|c| !c.read_only)
                                .map(|c| {
                                    SelectOption::new(c.id.as_str(), c.display_name)
                                        .swatch(accent_css(c.color.hex))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                }
                column(class = "cal-aux-import-list") {
                    {move || {
                        let Some(preview) = controller.import_preview.get() else {
                            return Vec::new();
                        };
                        let zone = controller.display_zone();
                        let use_24h = controller.use_24h();
                        let conflicts = controller.detect_import_conflicts(&preview.document);
                        let mut rows: Vec<AnyView> = Vec::new();
                        if !conflicts.is_empty() {
                            let summary = format!(
                                "{} {}",
                                conflicts.len(),
                                text("cal-import-conflict-count-suffix")
                            );
                            rows.push(AnyView::new(view! {
                                row(class = "cal-sync-conflict-head") {
                                    Tag(tone = TagTone::Warning, size = TagSize::Xs, tabular = true) {
                                        {summary}
                                    }
                                }
                            }));
                        }
                        rows.extend(preview.document.events.into_iter().take(5).map(|ev| {
                            let span = ev.timing.in_zone(zone);
                            let when = format_span_summary(&span, use_24h);
                            let badges: Vec<AnyView> = conflicts
                                .iter()
                                .filter(|c| c.import_uid == ev.uid)
                                .map(|c| {
                                    let label = if c.same_uid_update {
                                        text("cal-import-updates-existing")
                                    } else {
                                        format!(
                                            "{}: {}",
                                            text("cal-import-conflict-with"),
                                            c.conflicting_summary
                                        )
                                    };
                                    AnyView::new(view! {
                                        Tag(tone = TagTone::Warning, size = TagSize::Xs) {
                                            {label}
                                        }
                                    })
                                })
                                .collect();
                            AnyView::new(view! {
                                column(class = "cal-aux-import-card") {
                                    text(class = "cal-aux-import-title") { {ev.summary} }
                                    text(class = "cal-aux-import-meta cal-tabular") { {when} }
                                    {(!ev.location.is_empty()).then(|| AnyView::new(view! {
                                        text(class = "cal-aux-import-meta") { {ev.location} }
                                    }))}
                                    {(!badges.is_empty()).then(|| AnyView::new(view! {
                                        row(class = "cal-sync-btn-group") { {badges} }
                                    }))}
                                }
                            })
                        }));
                        rows
                    }}
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-import-action")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                )
            }
        }
    }
}
