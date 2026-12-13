//! Create / Edit Event `ModalDialog`, Recurring-aware Delete dialog, and Recurring Reschedule dialog.

mod confirm_dialogs;

pub use confirm_dialogs::{DeleteEventDialogProps, RescheduleRecurringDialogProps};

use chrono::{Duration, NaiveDateTime, NaiveTime};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps, SegmentedControlProps, SegmentedOption, SegmentedSize,
        ToggleSwitchProps, ToggleSwitchSize,
        dialog::{
            DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogSize,
            DialogTitleProps, ModalDialogProps,
        },
        field::{InputFieldProps, SearchChoiceFieldProps, SearchOption, TextareaFieldProps},
        notifications,
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    view::install_stylesheet,
    vocab::Role,
};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{
        AlarmTrigger, CalendarId, EditScope, EventDraft, EventStatus, EventTiming, RepeatPreset,
    },
    features::workspace_state::{CalendarController, EditorMode},
    shared::time::{
        COMMON_TIMEZONES, format_date_input, format_time, format_time_input, parse_date_input,
        parse_time_input, parse_tz,
    },
};

pub(super) const SHEET: &str = "gds-calendar-event-dialog";
pub(super) const CSS: &str = include_css!("event_dialog.css");

const REPEAT_OPTIONS: &[(&str, &str)] = &[
    ("none", "cal-rep-none"),
    ("daily", "cal-rep-daily"),
    ("weekdays", "cal-rep-weekdays"),
    ("weekly", "cal-rep-weekly"),
    ("biweekly", "cal-rep-biweekly"),
    ("monthly", "cal-rep-monthly"),
    ("yearly", "cal-rep-yearly"),
];

const REMINDER_OPTIONS: &[(&str, &str)] = &[
    ("none", "cal-rem-none"),
    ("5", "cal-rem-5"),
    ("10", "cal-rem-10"),
    ("15", "cal-rem-15"),
    ("30", "cal-rem-30"),
    ("60", "cal-rem-60"),
    ("1440", "cal-rem-1440"),
];

fn repeat_key(preset: &RepeatPreset) -> &'static str {
    match preset {
        RepeatPreset::None => "none",
        RepeatPreset::Daily => "daily",
        RepeatPreset::Weekdays => "weekdays",
        RepeatPreset::Weekly => "weekly",
        RepeatPreset::Biweekly => "biweekly",
        RepeatPreset::Monthly => "monthly",
        RepeatPreset::Yearly => "yearly",
        RepeatPreset::Custom(_) => "weekly",
    }
}

fn preset_from_key(key: &str) -> RepeatPreset {
    match key {
        "daily" => RepeatPreset::Daily,
        "weekdays" => RepeatPreset::Weekdays,
        "weekly" => RepeatPreset::Weekly,
        "biweekly" => RepeatPreset::Biweekly,
        "monthly" => RepeatPreset::Monthly,
        "yearly" => RepeatPreset::Yearly,
        _ => RepeatPreset::None,
    }
}

#[allow(clippy::too_many_lines)]
#[component]
pub fn EventEditorDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let title = RwSignal::new_local(String::new());
    let calendar_id = RwSignal::new_local(String::new());
    let all_day = RwSignal::new_local(false);
    let start_date = RwSignal::new_local(String::new());
    let start_time = RwSignal::new_local(String::new());
    let end_date = RwSignal::new_local(String::new());
    let end_time = RwSignal::new_local(String::new());
    let tz_choice = RwSignal::new_local("Asia/Shanghai".to_owned());
    let repeat_choice = RwSignal::new_local("none".to_owned());
    let reminder_choice = RwSignal::new_local("15".to_owned());
    let location = RwSignal::new_local(String::new());
    let conference_url = RwSignal::new_local(String::new());
    let description = RwSignal::new_local(String::new());
    let scope_choice = RwSignal::new_local("occurrence".to_owned());
    let status_val = RwSignal::new_local(EventStatus::Confirmed);

    let sync_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (controller.editor_open.get(), controller.editor_gen.get());
        if state.0
            && prev != Some(state)
            && let Some(req) = controller.editor_request.get_untracked()
        {
            let d = req.draft;
            title.set(d.summary);
            calendar_id.set(d.calendar_id.as_str().to_owned());
            location.set(d.location);
            conference_url.set(d.conference_url);
            description.set(d.description);
            repeat_choice.set(repeat_key(&d.repeat).to_owned());
            status_val.set(d.status);
            let rem = d
                .alarms
                .first()
                .and_then(AlarmTrigger::minutes_before_start)
                .map(|m| m.to_string())
                .unwrap_or_else(|| "none".to_owned());
            reminder_choice.set(rem);
            scope_choice.set(match req.scope {
                EditScope::Series => "series".to_owned(),
                EditScope::Occurrence(_) | EditScope::ThisAndFollowing(_) => {
                    "occurrence".to_owned()
                }
            });
            match d.timing {
                EventTiming::AllDay {
                    start,
                    end_exclusive,
                } => {
                    all_day.set(true);
                    let end_incl = end_exclusive.pred_opt().unwrap_or(start).max(start);
                    start_date.set(format_date_input(start));
                    end_date.set(format_date_input(end_incl));
                    start_time.set("09:00".to_owned());
                    end_time.set("10:00".to_owned());
                    tz_choice.set(controller.prefs.snapshot().display_tz);
                }
                EventTiming::Floating { start, end } => {
                    all_day.set(false);
                    start_date.set(format_date_input(start.date()));
                    start_time.set(format_time_input(start.time()));
                    end_date.set(format_date_input(end.date()));
                    end_time.set(format_time_input(end.time()));
                    tz_choice.set("floating".to_owned());
                }
                EventTiming::Zoned { start, end, tzid } => {
                    all_day.set(false);
                    let zone = parse_tz(&tzid);
                    let s = start.with_timezone(&zone).naive_local();
                    let e = end.with_timezone(&zone).naive_local();
                    start_date.set(format_date_input(s.date()));
                    start_time.set(format_time_input(s.time()));
                    end_date.set(format_date_input(e.date()));
                    end_time.set(format_time_input(e.time()));
                    tz_choice.set(tzid);
                }
            }
        }
        state
    });
    on_cleanup_local(move || drop(sync_fx));

    let is_valid = Signal::derive_local(move || {
        if title.with(|t| t.trim().is_empty()) {
            return false;
        }
        let Some(sd) = parse_date_input(&start_date.get()) else {
            return false;
        };
        let Some(ed) = parse_date_input(&end_date.get()) else {
            return false;
        };
        if all_day.get() {
            ed >= sd
        } else {
            let Some(st) = parse_time_input(&start_time.get()) else {
                return false;
            };
            let Some(et) = parse_time_input(&end_time.get()) else {
                return false;
            };
            NaiveDateTime::new(ed, et) >= NaiveDateTime::new(sd, st)
        }
    });

    let confirm_disabled = Signal::derive_local(move || !is_valid.get());

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision != DialogDecision::Confirm {
            return;
        }
        let Some(req) = controller.editor_request.get_untracked() else {
            return;
        };
        let Some(sd) = parse_date_input(&start_date.get_untracked()) else {
            return;
        };
        let Some(ed) = parse_date_input(&end_date.get_untracked()) else {
            return;
        };
        let timing = if all_day.get_untracked() {
            EventTiming::AllDay {
                start: sd,
                end_exclusive: ed.max(sd) + Duration::days(1),
            }
        } else {
            let st = parse_time_input(&start_time.get_untracked()).unwrap_or(NaiveTime::MIN);
            let et = parse_time_input(&end_time.get_untracked()).unwrap_or(st + Duration::hours(1));
            let s_dt = NaiveDateTime::new(sd, st);
            let e_dt = NaiveDateTime::new(ed, et);
            let tz_name = tz_choice.get_untracked();
            if tz_name == "floating" {
                EventTiming::Floating {
                    start: s_dt,
                    end: e_dt,
                }
            } else {
                EventTiming::zoned(parse_tz(&tz_name), s_dt, e_dt)
            }
        };
        let cal_str = calendar_id.get_untracked();
        let cal = cal_str
            .parse::<CalendarId>()
            .unwrap_or_else(|_| controller.default_writable_calendar());
        let alarms = reminder_choice
            .get_untracked()
            .parse::<i64>()
            .ok()
            .map(AlarmTrigger::before_start)
            .into_iter()
            .collect();
        let draft = EventDraft {
            calendar_id: cal,
            summary: title.get_untracked().trim().to_owned(),
            description: description.get_untracked(),
            location: location.get_untracked().trim().to_owned(),
            conference_url: conference_url.get_untracked().trim().to_owned(),
            categories: Vec::new(),
            timing,
            repeat: preset_from_key(&repeat_choice.get_untracked()),
            alarms,
            status: status_val.get_untracked(),
        };
        let scope = match &req.mode {
            EditorMode::Edit {
                occurrence,
                recurring: true,
                ..
            } if scope_choice.get_untracked() == "occurrence" => EditScope::Occurrence(*occurrence),
            _ => EditScope::Series,
        };
        if let Err(err) = controller.save_editor(req.mode, draft, scope) {
            notifications::error(err);
        }
    });

    let dialog_title = Signal::derive_local(move || match controller.editor_request.get() {
        Some(req) if matches!(req.mode, EditorMode::Edit { .. }) => text("cal-edit-event"),
        _ => text("cal-new-event"),
    });

    let is_recurring_edit = Signal::derive_local(move || {
        matches!(
            controller.editor_request.get().map(|r| r.mode),
            Some(EditorMode::Edit {
                recurring: true,
                ..
            })
        )
    });

    let title_bind = Binding::controlled(
        Signal::derive_local(move || title.get()),
        move |v: String| title.set(v),
    );
    let cal_bind = Binding::controlled(
        Signal::derive_local(move || calendar_id.get()),
        move |v: String| calendar_id.set(v),
    );
    let allday_bind = Binding::controlled(
        Signal::derive_local(move || all_day.get()),
        move |v: bool| all_day.set(v),
    );
    let sd_bind = Binding::controlled(
        Signal::derive_local(move || start_date.get()),
        move |v: String| start_date.set(v),
    );
    let st_bind = Binding::controlled(
        Signal::derive_local(move || start_time.get()),
        move |v: String| start_time.set(v),
    );
    let ed_bind = Binding::controlled(
        Signal::derive_local(move || end_date.get()),
        move |v: String| end_date.set(v),
    );
    let et_bind = Binding::controlled(
        Signal::derive_local(move || end_time.get()),
        move |v: String| end_time.set(v),
    );
    let tz_bind = Binding::controlled(
        Signal::derive_local(move || tz_choice.get()),
        move |v: String| tz_choice.set(v),
    );
    let rep_bind = Binding::controlled(
        Signal::derive_local(move || repeat_choice.get()),
        move |v: String| repeat_choice.set(v),
    );
    let rem_bind = Binding::controlled(
        Signal::derive_local(move || reminder_choice.get()),
        move |v: String| reminder_choice.set(v),
    );
    let loc_bind = Binding::controlled(
        Signal::derive_local(move || location.get()),
        move |v: String| location.set(v),
    );
    let conf_bind = Binding::controlled(
        Signal::derive_local(move || conference_url.get()),
        move |v: String| conference_url.set(v),
    );
    let desc_bind = Binding::controlled(
        Signal::derive_local(move || description.get()),
        move |v: String| description.set(v),
    );

    let scope_options = Signal::derive_local(|| {
        vec![
            SegmentedOption::new("occurrence", text("cal-ed-this-occ")),
            SegmentedOption::new("series", text("cal-ed-entire-series")),
        ]
    });

    view! {
        ModalDialog(
            open = controller.editor_open,
            size = DialogSize::Md,
            generation = controller.editor_gen,
            disabled = confirm_disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || dialog_title.get()} }
            }
            scroll(class = "cal-ed-scroll") {
                column(class = "cal-ed-body") {
                    // Recurring edit scope selector
                    {move || {
                        if !is_recurring_edit.get() {
                            return AnyView::new(());
                        }
                        AnyView::new(view! {
                            row(class = "cal-ed-row") {
                                text(class = "cal-ed-label") { {text("cal-ed-apply-to")} }
                                SegmentedControl(
                                    options = scope_options,
                                    value = Signal::derive_local(move || scope_choice.get()),
                                    size = SegmentedSize::Sm,
                                    on_change = UnsyncCallback::new(move |val: String| scope_choice.set(val)),
                                )
                            }
                        })
                    }}

                    // Summary
                    column(class = "cal-ed-field") {
                        text(class = "cal-ed-label") { {move || text("cal-ed-title")} }
                        InputField(
                            value = title_bind,
                            compact = true,
                            placeholder = Signal::derive_local(|| text("cal-ed-title-ph")),
                            label = Signal::derive_local(|| text("cal-ed-title")),
                        )
                    }

                    // Calendar & All-Day row
                    row(class = "cal-ed-split") {
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-calendar")} }
                            Select(value = cal_bind) {
                                SelectTrigger { SelectValue() }
                                SelectContent {
                                    {move || {
                                        controller
                                            .collections()
                                            .into_iter()
                                            .filter(|c| !c.read_only)
                                            .map(|c| {
                                                let val = c.id.as_str().to_owned();
                                                let name = c.display_name.clone();
                                                AnyView::new(view! {
                                                    SelectItem(value = val, text = name.clone()) { {name} }
                                                })
                                            })
                                            .collect::<Vec<_>>()
                                    }}
                                }
                            }
                        }
                        row(class = "cal-ed-switch-col") {
                            text(class = "cal-ed-label") { {move || text("cal-all-day")} }
                            ToggleSwitch(
                                checked = allday_bind,
                                size = ToggleSwitchSize::Sm,
                                label = text("cal-all-day"),
                            )
                        }
                    }

                    // Start & End Date/Time
                    row(class = "cal-ed-split") {
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-start")} }
                            row(class = "cal-ed-dt") {
                                InputField(
                                    class = "cal-ed-flex cal-tabular",
                                    value = sd_bind,
                                    compact = true,
                                    placeholder = Signal::stored_local("YYYY-MM-DD".to_owned()),
                                    label = Signal::derive_local(|| text("cal-ed-start")),
                                )
                                box {
                                    {move || {
                                        if all_day.get() {
                                            AnyView::new(())
                                        } else {
                                            AnyView::new(view! {
                                                InputField(
                                                    class = "cal-ed-time cal-tabular",
                                                    value = st_bind,
                                                    compact = true,
                                                    placeholder = Signal::stored_local("09:00".to_owned()),
                                                    label = Signal::derive_local(|| text("cal-ed-start")),
                                                )
                                            })
                                        }
                                    }}
                                }
                            }
                        }
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-end")} }
                            row(class = "cal-ed-dt") {
                                InputField(
                                    class = "cal-ed-flex cal-tabular",
                                    value = ed_bind,
                                    compact = true,
                                    placeholder = Signal::stored_local("YYYY-MM-DD".to_owned()),
                                    label = Signal::derive_local(|| text("cal-ed-end")),
                                )
                                box {
                                    {move || {
                                        if all_day.get() {
                                            AnyView::new(())
                                        } else {
                                            AnyView::new(view! {
                                                InputField(
                                                    class = "cal-ed-time cal-tabular",
                                                    value = et_bind,
                                                    compact = true,
                                                    placeholder = Signal::stored_local("10:00".to_owned()),
                                                    label = Signal::derive_local(|| text("cal-ed-end")),
                                                )
                                            })
                                        }
                                    }}
                                }
                            }
                        }
                    }

                    // VFREEBUSY Smart Slot Picker
                    column(class = "cal-ed-field") {
                        row(class = "cal-ed-slots-head") {
                            Icon(name = IconName::Sparkles, size = 12.0, class = "cal-muted")
                            text(class = "cal-ed-label") { {move || text("cal-suggest-slot")} }
                        }
                        row(class = "cal-ed-slots") {
                            {move || {
                                let Some(sd) = parse_date_input(&start_date.get()) else {
                                    return Vec::new();
                                };
                                let use_24h = controller.use_24h();
                                let slots = controller.suggest_free_slots_for(sd, 60);
                                if slots.is_empty() {
                                    return vec![AnyView::new(view! {
                                        text(class = "cal-ed-sub") { {text("cal-no-free-slots")} }
                                    })];
                                }
                                slots
                                    .into_iter()
                                    .take(3)
                                    .map(|slot| {
                                        let s = slot.start.naive_local().time();
                                        let e = (slot.start + Duration::hours(1))
                                            .min(slot.end)
                                            .naive_local()
                                            .time();
                                        let label = format!(
                                            "{}–{}",
                                            format_time(s, use_24h),
                                            format_time(e, use_24h)
                                        );
                                        let s_in = format_time_input(s);
                                        let e_in = format_time_input(e);
                                        let d_in = format_date_input(sd);
                                        AnyView::new(view! {
                                            row(
                                                class = "cal-ed-slot-chip",
                                                a11y:role = Role::Button,
                                                a11y:label = label.clone(),
                                                on:click = move |_| {
                                                    all_day.set(false);
                                                    start_date.set(d_in.clone());
                                                    end_date.set(d_in.clone());
                                                    start_time.set(s_in.clone());
                                                    end_time.set(e_in.clone());
                                                },
                                            ) {
                                                Icon(name = IconName::Clock, size = 11.0, class = "cal-muted")
                                                text(class = "cal-ed-slot-text cal-tabular") { {label} }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }

                    // Timezone & Recurrence
                    row(class = "cal-ed-split") {
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-timezone")} }
                            SearchChoiceField(
                                value = tz_bind,
                                options = Signal::derive_local(|| {
                                    let mut items = Vec::with_capacity(chrono_tz::TZ_VARIANTS.len() + 2);
                                    for &(id, label) in COMMON_TIMEZONES {
                                        items.push(SearchOption::new(id, label).with_keywords([id]));
                                    }
                                    for tz in chrono_tz::TZ_VARIANTS {
                                        let name = tz.name();
                                        if COMMON_TIMEZONES.iter().any(|&(id, _)| id == name) {
                                            continue;
                                        }
                                        items.push(
                                            SearchOption::new(name, name.replace('_', " "))
                                                .with_keywords([name.to_owned()]),
                                        );
                                    }
                                    items.push(SearchOption::new("floating", text("cal-tz-floating")));
                                    items
                                }),
                                label = Signal::derive_local(|| text("cal-ed-timezone")),
                            )
                        }
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-repeat")} }
                            Select(value = rep_bind) {
                                SelectTrigger { SelectValue() }
                                SelectContent {
                                    {REPEAT_OPTIONS
                                        .iter()
                                        .map(|&(val, label_key)| {
                                            let lbl = text(label_key);
                                            AnyView::new(view! {
                                                SelectItem(value = val.to_owned(), text = lbl.clone()) { {lbl} }
                                            })
                                        })
                                        .collect::<Vec<_>>()}
                                }
                            }
                        }
                    }

                    // Location & Reminder
                    row(class = "cal-ed-split") {
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-location")} }
                            InputField(
                                value = loc_bind,
                                compact = true,
                                placeholder = Signal::derive_local(|| text("cal-ed-location-ph")),
                                label = Signal::derive_local(|| text("cal-ed-location")),
                            )
                        }
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-ed-reminder")} }
                            Select(value = rem_bind) {
                                SelectTrigger { SelectValue() }
                                SelectContent {
                                    {REMINDER_OPTIONS
                                        .iter()
                                        .map(|&(val, label_key)| {
                                            let lbl = text(label_key);
                                            AnyView::new(view! {
                                                SelectItem(value = val.to_owned(), text = lbl.clone()) { {lbl} }
                                            })
                                        })
                                        .collect::<Vec<_>>()}
                                }
                            }
                        }
                    }

                    // Conference URL
                    column(class = "cal-ed-field") {
                        text(class = "cal-ed-label") { {move || text("cal-ed-conf-url")} }
                        InputField(
                            value = conf_bind,
                            compact = true,
                            leading_icon = IconName::Video,
                            placeholder = Signal::stored_local("https://meet.gandesktop.org/…".to_owned()),
                            label = Signal::derive_local(|| text("cal-ed-conf-url")),
                        )
                    }

                    // Description
                    column(class = "cal-ed-field") {
                        text(class = "cal-ed-label") { {move || text("cal-notes")} }
                        TextareaField(
                            value = desc_bind,
                            placeholder = text("cal-ed-notes-ph"),
                            label = text("cal-notes"),
                        )
                    }
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-save")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                    disabled = confirm_disabled,
                )
            }
        }
    }
}
