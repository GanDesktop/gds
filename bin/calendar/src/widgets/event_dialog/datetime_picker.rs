//! Cohesive Time Card backed by GDS shared `DatePickerField` & `TimePickerField` controls,
//! conflict-aware free-slot footer, and pure duration/clamping helpers for
//! [`super::EventEditorDialog`].

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps, ToggleSwitchProps, ToggleSwitchSize,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{DatePickerFieldProps, TimePickerFieldProps, WeekStartDay},
    },
};
use zgui::{prelude::*, view, vocab::Role};
use zgui_ui_primitives::Binding;

use crate::{
    features::workspace_state::CalendarController,
    shared::time::{
        format_date_input, format_time, format_time_input, parse_date_input, parse_time_input,
    },
};

#[derive(Clone, Copy)]
pub(super) struct DialogTimeSignals {
    pub all_day: RwSignal<bool, LocalStorage>,
    pub start_date: RwSignal<String, LocalStorage>,
    pub start_time: RwSignal<String, LocalStorage>,
    pub end_date: RwSignal<String, LocalStorage>,
    pub end_time: RwSignal<String, LocalStorage>,
}

/// Preserves the previous event duration (floored at 30 min for timed events, 0 days for all-day)
/// when the start date or start time changes.
pub(super) fn shift_end_for_new_start(
    old_sd: NaiveDate,
    old_st: NaiveTime,
    old_ed: NaiveDate,
    old_et: NaiveTime,
    new_sd: NaiveDate,
    new_st: NaiveTime,
    all_day: bool,
) -> (NaiveDate, NaiveTime) {
    if all_day {
        let span_days = (old_ed - old_sd).num_days().max(0);
        return (new_sd + Duration::days(span_days), old_et);
    }
    let duration = (NaiveDateTime::new(old_ed, old_et) - NaiveDateTime::new(old_sd, old_st))
        .max(Duration::minutes(30));
    let new_end = NaiveDateTime::new(new_sd, new_st) + duration;
    (new_end.date(), new_end.time())
}

/// Clamps the end date/time so it never precedes the start date/time.
pub(super) fn ensure_end_not_before_start(
    sd: NaiveDate,
    st: NaiveTime,
    ed: NaiveDate,
    et: NaiveTime,
    all_day: bool,
) -> (NaiveDate, NaiveTime) {
    if all_day {
        return (ed.max(sd), et);
    }
    if NaiveDateTime::new(ed, et) < NaiveDateTime::new(sd, st) {
        (sd, st)
    } else {
        (ed, et)
    }
}

fn render_slot_chips(
    controller: CalendarController,
    ts: DialogTimeSignals,
    sd: NaiveDate,
    dur_min: i64,
) -> AnyView {
    let slot_dur = dur_min.clamp(30, 60);
    let use_24h = controller.use_24h();
    let slots = controller.suggest_free_slots_for(sd, slot_dur);
    if slots.is_empty() {
        return AnyView::new(view! { text(class = "cal-ed-sub") { {text("cal-no-free-slots")} } });
    }
    let chips = slots
        .into_iter()
        .take(3)
        .map(|slot| {
            let s = slot.start.naive_local().time();
            let e = (slot.start + Duration::minutes(slot_dur))
                .min(slot.end)
                .naive_local()
                .time();
            let label = format!("{}–{}", format_time(s, use_24h), format_time(e, use_24h));
            let (s_in, e_in, d_in) = (
                format_time_input(s),
                format_time_input(e),
                format_date_input(sd),
            );
            AnyView::new(view! {
                row(
                    class = "cal-ed-slot-chip",
                    a11y:role = Role::Button,
                    a11y:label = label.clone(),
                    on:click = move |_| {
                        ts.all_day.set(false);
                        ts.start_date.set(d_in.clone());
                        ts.end_date.set(d_in.clone());
                        ts.start_time.set(s_in.clone());
                        ts.end_time.set(e_in.clone());
                    },
                ) {
                    Icon(name = IconName::Clock, size = 11.0, class = "cal-muted")
                    text(class = "cal-ed-slot-text cal-tabular") { {label} }
                }
            })
        })
        .collect::<Vec<_>>();
    AnyView::new(view! { row(class = "cal-ed-slots") { {chips} } })
}

pub(super) fn render_time_card(
    controller: CalendarController,
    ts: DialogTimeSignals,
    allday_bind: Binding<bool>,
    show_free_slots: RwSignal<bool, LocalStorage>,
    conflict_title: Signal<Option<String>, LocalStorage>,
) -> AnyView {
    let week_start = Signal::derive_local(move || match controller.week_start() {
        crate::entities::WeekStart::Monday => WeekStartDay::Monday,
        crate::entities::WeekStart::Sunday => WeekStartDay::Sunday,
    });
    let today = Signal::derive_local(move || controller.today());
    let use_24h = Signal::derive_local(move || controller.use_24h());
    let range_start = Signal::derive_local(move || parse_date_input(&ts.start_date.get()));
    let range_end = Signal::derive_local(move || parse_date_input(&ts.end_date.get()));
    let end_ref_start = Signal::derive_local(move || {
        let sd = parse_date_input(&ts.start_date.get())?;
        let ed = parse_date_input(&ts.end_date.get())?;
        (sd == ed)
            .then(|| parse_time_input(&ts.start_time.get()))
            .flatten()
    });

    let start_date_bind = Binding::controlled(
        Signal::derive_local(move || {
            parse_date_input(&ts.start_date.get()).unwrap_or_else(|| controller.today())
        }),
        move |new_sd: NaiveDate| {
            let is_ad = ts.all_day.get_untracked();
            let old_sd = parse_date_input(&ts.start_date.get_untracked()).unwrap_or(new_sd);
            let old_ed = parse_date_input(&ts.end_date.get_untracked()).unwrap_or(old_sd);
            let old_st = parse_time_input(&ts.start_time.get_untracked()).unwrap_or(NaiveTime::MIN);
            let old_et = parse_time_input(&ts.end_time.get_untracked()).unwrap_or(old_st);
            let (new_ed, new_et) =
                shift_end_for_new_start(old_sd, old_st, old_ed, old_et, new_sd, old_st, is_ad);
            ts.start_date.set(format_date_input(new_sd));
            ts.end_date.set(format_date_input(new_ed));
            if !is_ad {
                ts.end_time.set(format_time_input(new_et));
            }
        },
    );
    let end_date_bind = Binding::controlled(
        Signal::derive_local(move || {
            parse_date_input(&ts.end_date.get()).unwrap_or_else(|| controller.today())
        }),
        move |new_ed: NaiveDate| {
            let is_ad = ts.all_day.get_untracked();
            let sd = parse_date_input(&ts.start_date.get_untracked()).unwrap_or(new_ed);
            let st = parse_time_input(&ts.start_time.get_untracked()).unwrap_or(NaiveTime::MIN);
            let et = parse_time_input(&ts.end_time.get_untracked()).unwrap_or(st);
            let (ed, clamped_et) = ensure_end_not_before_start(sd, st, new_ed, et, is_ad);
            ts.end_date.set(format_date_input(ed));
            if !is_ad {
                ts.end_time.set(format_time_input(clamped_et));
            }
        },
    );
    let start_time_bind = Binding::controlled(
        Signal::derive_local(move || {
            parse_time_input(&ts.start_time.get()).unwrap_or(NaiveTime::MIN)
        }),
        move |new_st: NaiveTime| {
            let old_sd = parse_date_input(&ts.start_date.get_untracked())
                .unwrap_or_else(|| controller.today_untracked());
            let old_ed = parse_date_input(&ts.end_date.get_untracked()).unwrap_or(old_sd);
            let old_st = parse_time_input(&ts.start_time.get_untracked()).unwrap_or(new_st);
            let old_et = parse_time_input(&ts.end_time.get_untracked()).unwrap_or(old_st);
            let (new_ed, new_et) =
                shift_end_for_new_start(old_sd, old_st, old_ed, old_et, old_sd, new_st, false);
            ts.start_time.set(format_time_input(new_st));
            ts.end_date.set(format_date_input(new_ed));
            ts.end_time.set(format_time_input(new_et));
        },
    );
    let end_time_bind = Binding::controlled(
        Signal::derive_local(move || {
            parse_time_input(&ts.end_time.get()).unwrap_or(NaiveTime::MIN)
        }),
        move |new_et: NaiveTime| {
            let sd = parse_date_input(&ts.start_date.get_untracked())
                .unwrap_or_else(|| controller.today_untracked());
            let ed = parse_date_input(&ts.end_date.get_untracked()).unwrap_or(sd);
            let st = parse_time_input(&ts.start_time.get_untracked()).unwrap_or(NaiveTime::MIN);
            let (clamped_ed, clamped_et) = ensure_end_not_before_start(sd, st, ed, new_et, false);
            if clamped_ed != ed {
                ts.end_date.set(format_date_input(clamped_ed));
            }
            ts.end_time.set(format_time_input(clamped_et));
        },
    );

    AnyView::new(view! {
        column(class = "cal-ed-time-card") {
            row(class = "cal-ed-time-card__head") {
                text(class = "cal-ed-label") { {move || text("cal-ed-time-section")} }
                row(class = "cal-ed-allday-toggle") {
                    text(class = "cal-ed-sub") { {move || text("cal-all-day")} }
                    ToggleSwitch(checked = allday_bind, size = ToggleSwitchSize::Sm, label = text("cal-all-day"))
                }
            }
            row(class = "cal-ed-dt-row") {
                text(class = "cal-ed-dt-label") { {move || text("cal-ed-start")} }
                box(class = "cal-ed-dt-date") {
                    DatePickerField(
                        value = start_date_bind,
                        today = today,
                        week_start = week_start,
                        range_start = range_start,
                        range_end = range_end,
                        compact = true,
                        label = Signal::derive_local(|| text("cal-ed-start")),
                    )
                }
                {move || {
                    if ts.all_day.get() {
                        return AnyView::new(());
                    }
                    AnyView::new(view! {
                        box(class = "cal-ed-dt-time") {
                            TimePickerField(
                                value = start_time_bind,
                                use_24h = use_24h,
                                step_minutes = 15,
                                compact = true,
                                label = Signal::derive_local(|| text("cal-ed-start")),
                            )
                        }
                    })
                }}
            }
            row(class = "cal-ed-dt-row") {
                text(class = "cal-ed-dt-label") { {move || text("cal-ed-end")} }
                box(class = "cal-ed-dt-date") {
                    DatePickerField(
                        value = end_date_bind,
                        today = today,
                        week_start = week_start,
                        range_start = range_start,
                        range_end = range_end,
                        compact = true,
                        label = Signal::derive_local(|| text("cal-ed-end")),
                    )
                }
                {move || {
                    if ts.all_day.get() {
                        return AnyView::new(());
                    }
                    AnyView::new(view! {
                        box(class = "cal-ed-dt-time") {
                            TimePickerField(
                                value = end_time_bind,
                                use_24h = use_24h,
                                step_minutes = 15,
                                reference_start = end_ref_start,
                                compact = true,
                                label = Signal::derive_local(|| text("cal-ed-end")),
                            )
                        }
                    })
                }}
            }
            {move || {
                if ts.all_day.get() {
                    return AnyView::new(());
                }
                let sd = parse_date_input(&ts.start_date.get()).unwrap_or_else(|| controller.today());
                let ed = parse_date_input(&ts.end_date.get()).unwrap_or(sd);
                let st = parse_time_input(&ts.start_time.get()).unwrap_or(NaiveTime::MIN);
                let et = parse_time_input(&ts.end_time.get()).unwrap_or(st);
                let dur_min = (NaiveDateTime::new(ed, et) - NaiveDateTime::new(sd, st)).num_minutes();
                if let Some(title) = conflict_title.get() {
                    let msg = format!("{} {title}", text("cal-ed-conflict-prefix"));
                    return AnyView::new(view! {
                        column(class = "cal-ed-conflict-box") {
                            row(class = "cal-ed-conflict-box__head") {
                                Icon(name = IconName::CircleAlert, size = 13.0, class = "cal-ed-conflict-icon")
                                text(class = "cal-ed-conflict-box__text cal-ellipsis") { {msg} }
                            }
                            {render_slot_chips(controller, ts, sd, dur_min)}
                        }
                    });
                }
                let open = show_free_slots.get();
                AnyView::new(view! {
                    column(class = "cal-ed-free-wrap") {
                        row(class = "cal-ed-free-toggle") {
                            Button(
                                variant = ButtonVariant::Ghost,
                                size = ButtonSize::Xs,
                                icon = IconName::Clock,
                                on:click = move |_| show_free_slots.update(|v| *v = !*v),
                            ) {
                                {if open { text("cal-ed-hide-free-slot") } else { text("cal-ed-find-free-slot") }}
                            }
                        }
                        {if open { render_slot_chips(controller, ts, sd, dur_min) } else { AnyView::new(()) }}
                    }
                })
            }}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn shift_end_preserves_timed_duration_and_crosses_midnight() {
        assert_eq!(
            shift_end_for_new_start(
                d(2026, 12, 13),
                t(14, 0),
                d(2026, 12, 13),
                t(15, 30),
                d(2026, 12, 14),
                t(10, 0),
                false,
            ),
            (d(2026, 12, 14), t(11, 30)),
        );
        assert_eq!(
            shift_end_for_new_start(
                d(2026, 12, 13),
                t(14, 0),
                d(2026, 12, 13),
                t(15, 0),
                d(2026, 12, 13),
                t(23, 30),
                false,
            ),
            (d(2026, 12, 14), t(0, 30)),
        );
    }

    #[test]
    fn shift_end_floors_short_or_inverted_timed_duration_to_30_minutes() {
        assert_eq!(
            shift_end_for_new_start(
                d(2026, 12, 13),
                t(14, 0),
                d(2026, 12, 13),
                t(14, 15),
                d(2026, 12, 15),
                t(9, 0),
                false,
            ),
            (d(2026, 12, 15), t(9, 30)),
        );
        assert_eq!(
            shift_end_for_new_start(
                d(2026, 12, 13),
                t(14, 0),
                d(2026, 12, 13),
                t(13, 0),
                d(2026, 12, 13),
                t(16, 0),
                false,
            ),
            (d(2026, 12, 13), t(16, 30)),
        );
    }

    #[test]
    fn shift_end_preserves_all_day_span_days() {
        assert_eq!(
            shift_end_for_new_start(
                d(2026, 12, 13),
                t(9, 0),
                d(2026, 12, 15),
                t(10, 0),
                d(2026, 12, 20),
                t(9, 0),
                true,
            ),
            (d(2026, 12, 22), t(10, 0)),
        );
        assert_eq!(
            shift_end_for_new_start(
                d(2026, 12, 13),
                t(9, 0),
                d(2026, 12, 12),
                t(10, 0),
                d(2026, 12, 20),
                t(9, 0),
                true,
            ),
            (d(2026, 12, 20), t(10, 0)),
        );
    }

    #[test]
    fn ensure_end_clamps_inverted_ranges_only() {
        assert_eq!(
            ensure_end_not_before_start(d(2026, 12, 13), t(9, 0), d(2026, 12, 11), t(10, 0), true),
            (d(2026, 12, 13), t(10, 0)),
        );
        assert_eq!(
            ensure_end_not_before_start(d(2026, 12, 13), t(9, 0), d(2026, 12, 16), t(10, 0), true),
            (d(2026, 12, 16), t(10, 0)),
        );
        assert_eq!(
            ensure_end_not_before_start(
                d(2026, 12, 13),
                t(14, 0),
                d(2026, 12, 13),
                t(13, 30),
                false
            ),
            (d(2026, 12, 13), t(14, 0)),
        );
        assert_eq!(
            ensure_end_not_before_start(
                d(2026, 12, 13),
                t(14, 0),
                d(2026, 12, 13),
                t(14, 0),
                false
            ),
            (d(2026, 12, 13), t(14, 0)),
        );
        assert_eq!(
            ensure_end_not_before_start(d(2026, 12, 13), t(14, 0), d(2026, 12, 14), t(1, 0), false),
            (d(2026, 12, 14), t(1, 0)),
        );
    }
}
