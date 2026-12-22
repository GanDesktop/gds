//! Create / Edit Event `ModalDialog` organized into 2 clean tabs (`Basic` | `People & More`),
//! with floating Date/Time pickers, conflict-aware free-slot recommendations,
//! custom RRULE / RFC 7529 builder, multi-`VALARM` list, `ATTENDEE` editor, and 3-way scope.

mod alarms_editor;
mod attendees_editor;
mod confirm_dialogs;
mod datetime_picker;
mod recurrence_editor;

pub use confirm_dialogs::{DeleteEventDialogProps, RescheduleRecurringDialogProps};

use chrono::{Duration, NaiveDateTime, NaiveTime};
use datetime_picker::{DialogTimeSignals, render_time_card};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, SegmentedControlProps, SegmentedOption, SegmentedSize, SelectFieldProps,
        SelectOption, TabsListProps, TabsProps, TabsSize, TabsTriggerProps, TabsVariant,
        dialog::{
            DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogSize,
            DialogTitleProps, ModalDialogProps,
        },
        field::{
            InputFieldProps, SearchChoiceFieldProps, SearchOption, TagsInputFieldProps,
            TextareaFieldProps,
        },
        notifications,
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    view::install_stylesheet,
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{
        AlarmTrigger, CalendarId, CustomRecurrenceForm, DateWindow, EditScope, EventDraft,
        EventStatus, EventTiming, OccurrenceSpan, Participant, RecurrenceRule, RepeatPreset,
    },
    features::{
        formatting::accent_css,
        workspace_state::{CalendarController, EditorMode},
    },
    shared::time::{
        COMMON_TIMEZONES, format_date_input, format_time_input, parse_date_input, parse_time_input,
        parse_tz,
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
    ("custom", "cal-rep-custom"),
];

const REMINDER_QUICK_OPTIONS: &[(&str, &str)] = &[
    ("none", "cal-rem-none"),
    ("0", "cal-rem-0"),
    ("5", "cal-rem-5"),
    ("10", "cal-rem-10"),
    ("15", "cal-rem-15"),
    ("30", "cal-rem-30"),
    ("60", "cal-rem-60"),
    ("120", "cal-rem-120"),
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
        RepeatPreset::Custom(_) => "custom",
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

fn tz_options() -> Vec<SearchOption> {
    let mut items = Vec::with_capacity(chrono_tz::TZ_VARIANTS.len() + 2);
    for &(id, label) in COMMON_TIMEZONES {
        items.push(SearchOption::new(id, label).with_keywords([id]));
    }
    for tz in chrono_tz::TZ_VARIANTS {
        let name = tz.name();
        if !COMMON_TIMEZONES.iter().any(|&(id, _)| id == name) {
            items.push(
                SearchOption::new(name, name.replace('_', " ")).with_keywords([name.to_owned()]),
            );
        }
    }
    items.push(SearchOption::new("floating", text("cal-tz-floating")));
    items
}

fn bind_str(sig: RwSignal<String, LocalStorage>) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || sig.get()), move |v: String| {
        sig.set(v)
    })
}

fn reminder_quick_value(items: &[AlarmTrigger]) -> String {
    match items.first().and_then(AlarmTrigger::minutes_before_start) {
        Some(m @ (0 | 5 | 10 | 15 | 30 | 60 | 120 | 1440)) => m.to_string(),
        _ => "none".to_owned(),
    }
}

fn apply_reminder_quick(alarms: RwSignal<Vec<AlarmTrigger>, LocalStorage>, key: &str) {
    if key == "none" {
        alarms.update(Vec::clear);
        return;
    }
    if let Ok(mins) = key.parse::<i64>() {
        let trigger = AlarmTrigger::before_start(mins);
        alarms.update(|items| {
            if items.is_empty() {
                items.push(trigger);
            } else {
                items[0] = trigger;
                let mut i = 1;
                while i < items.len() {
                    if items[i] == trigger {
                        items.remove(i);
                    } else {
                        i += 1;
                    }
                }
            }
        });
    }
}

#[allow(clippy::too_many_lines)]
#[component]
pub fn EventEditorDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let title = RwSignal::new_local(String::new());
    let title_ref = NodeRef::new();
    let calendar_id = RwSignal::new_local(String::new());
    let all_day = RwSignal::new_local(false);
    let start_date = RwSignal::new_local(String::new());
    let start_time = RwSignal::new_local(String::new());
    let end_date = RwSignal::new_local(String::new());
    let end_time = RwSignal::new_local(String::new());
    let tz_choice = RwSignal::new_local("Asia/Shanghai".to_owned());
    let repeat_choice = RwSignal::new_local("none".to_owned());
    let custom_form = RwSignal::new_local(CustomRecurrenceForm::default());
    let existing_custom_rule = RwSignal::new_local(Option::<RecurrenceRule>::None);
    let alarms = RwSignal::new_local(Vec::<AlarmTrigger>::new());
    let attendees = RwSignal::new_local(Vec::<Participant>::new());
    let categories = RwSignal::new_local(Vec::<String>::new());
    let location = RwSignal::new_local(String::new());
    let conference_url = RwSignal::new_local(String::new());
    let description = RwSignal::new_local(String::new());
    let scope_choice = RwSignal::new_local("occurrence".to_owned());
    let status_val = RwSignal::new_local(EventStatus::Confirmed);
    let active_tab = RwSignal::new_local("basic".to_owned());
    let show_free_slots = RwSignal::new_local(false);

    let ts = DialogTimeSignals {
        all_day,
        start_date,
        start_time,
        end_date,
        end_time,
    };

    let sync_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (controller.editor_open.get(), controller.editor_gen.get());
        if state.0
            && prev != Some(state)
            && let Some(req) = controller.editor_request.get_untracked()
        {
            let is_edit = matches!(req.mode, EditorMode::Edit { .. });
            let default_tz = controller.prefs.snapshot().display_tz;
            let d = req.draft;
            active_tab.set("basic".to_owned());
            show_free_slots.set(false);
            title.set(d.summary);
            calendar_id.set(d.calendar_id.as_str().to_owned());
            location.set(d.location);
            conference_url.set(d.conference_url);
            description.set(d.description);
            categories.set(d.categories);
            alarms.set(d.alarms);
            attendees.set(d.attendees);
            status_val.set(d.status);
            match &d.repeat {
                RepeatPreset::Custom(rule) => {
                    repeat_choice.set("custom".to_owned());
                    custom_form.set(CustomRecurrenceForm::from_rule(rule));
                    existing_custom_rule.set(Some(rule.clone()));
                }
                other => {
                    repeat_choice.set(repeat_key(other).to_owned());
                    custom_form.set(CustomRecurrenceForm::default());
                    existing_custom_rule.set(None);
                }
            }
            scope_choice.set(match req.scope {
                EditScope::Series => "series".to_owned(),
                EditScope::ThisAndFollowing(_) => "following".to_owned(),
                EditScope::Occurrence(_) => "occurrence".to_owned(),
            });
            match d.timing {
                EventTiming::AllDay {
                    start,
                    end_exclusive,
                } => {
                    all_day.set(true);
                    start_date.set(format_date_input(start));
                    end_date.set(format_date_input(
                        end_exclusive.pred_opt().unwrap_or(start).max(start),
                    ));
                    start_time.set("09:00".to_owned());
                    end_time.set("10:00".to_owned());
                    tz_choice.set(default_tz);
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
                    let (s, e) = (
                        start.with_timezone(&zone).naive_local(),
                        end.with_timezone(&zone).naive_local(),
                    );
                    start_date.set(format_date_input(s.date()));
                    start_time.set(format_time_input(s.time()));
                    end_date.set(format_date_input(e.date()));
                    end_time.set(format_time_input(e.time()));
                    tz_choice.set(tzid);
                }
            }
            if !is_edit {
                title_ref.focus();
            }
        }
        state
    });
    on_cleanup_local(move || drop(sync_fx));

    let is_valid = Signal::derive_local(move || {
        if title.with(|t| t.trim().is_empty()) {
            return false;
        }
        let (Some(sd), Some(ed)) = (
            parse_date_input(&start_date.get()),
            parse_date_input(&end_date.get()),
        ) else {
            return false;
        };
        if all_day.get() {
            ed >= sd
        } else {
            let (Some(st), Some(et)) = (
                parse_time_input(&start_time.get()),
                parse_time_input(&end_time.get()),
            ) else {
                return false;
            };
            NaiveDateTime::new(ed, et) >= NaiveDateTime::new(sd, st)
        }
    });
    let confirm_disabled = Signal::derive_local(move || !is_valid.get());

    let conflict_title = Signal::derive_local(move || {
        if all_day.get() {
            return None;
        }
        let (Some(sd), Some(ed), Some(st), Some(et)) = (
            parse_date_input(&start_date.get()),
            parse_date_input(&end_date.get()),
            parse_time_input(&start_time.get()),
            parse_time_input(&end_time.get()),
        ) else {
            return None;
        };
        let (s_dt, e_dt) = (NaiveDateTime::new(sd, st), NaiveDateTime::new(ed, et));
        if e_dt <= s_dt {
            return None;
        }
        let editing_uid = controller
            .editor_request
            .get()
            .and_then(|req| match req.mode {
                EditorMode::Edit { uid, .. } => Some(uid),
                EditorMode::Create => None,
            });
        controller
            .occurrences_in(DateWindow::single_day(sd))
            .into_iter()
            .find(|occ| {
                occ.event.status != EventStatus::Cancelled
                    && editing_uid.as_ref().is_none_or(|u| u != &occ.event.uid)
                    && matches!(occ.span, OccurrenceSpan::Timed { start, end }
                        if start.naive_local() < e_dt && end.naive_local() > s_dt)
            })
            .map(|occ| occ.event.summary.clone())
    });

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision != DialogDecision::Confirm {
            return;
        }
        let Some(req) = controller.editor_request.get_untracked() else {
            return;
        };
        let (Some(sd), Some(ed)) = (
            parse_date_input(&start_date.get_untracked()),
            parse_date_input(&end_date.get_untracked()),
        ) else {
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
            let (s_dt, e_dt) = (NaiveDateTime::new(sd, st), NaiveDateTime::new(ed, et));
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
        let rep_key = repeat_choice.get_untracked();
        let repeat = if rep_key == "custom" {
            let form = custom_form.get_untracked();
            let prev = existing_custom_rule.get_untracked();
            if let Some(ref p) = prev
                && CustomRecurrenceForm::from_rule(p) == form
            {
                RepeatPreset::Custom(p.clone())
            } else {
                match form.to_rule() {
                    Ok(rule) => RepeatPreset::Custom(rule),
                    Err(err) => {
                        notifications::error(err.to_string());
                        return;
                    }
                }
            }
        } else {
            preset_from_key(&rep_key)
        };
        let cal = calendar_id
            .get_untracked()
            .parse::<CalendarId>()
            .unwrap_or_else(|_| controller.default_writable_calendar());
        let categories = categories.get_untracked();
        let draft = EventDraft {
            calendar_id: cal,
            summary: title.get_untracked().trim().to_owned(),
            description: description.get_untracked(),
            location: location.get_untracked().trim().to_owned(),
            conference_url: conference_url.get_untracked().trim().to_owned(),
            categories,
            timing,
            repeat,
            alarms: alarms.get_untracked(),
            attendees: attendees.get_untracked(),
            status: status_val.get_untracked(),
        };
        let scope_key = scope_choice.get_untracked();
        let scope = match &req.mode {
            EditorMode::Edit {
                occurrence,
                recurring: true,
                ..
            } => match scope_key.as_str() {
                "occurrence" => EditScope::Occurrence(*occurrence),
                "following" => EditScope::ThisAndFollowing(*occurrence),
                _ => EditScope::Series,
            },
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
    let allday_bind = Binding::controlled(
        Signal::derive_local(move || all_day.get()),
        move |v: bool| {
            all_day.set(v);
            if v && let (Some(sd), Some(ed)) = (
                parse_date_input(&start_date.get_untracked()),
                parse_date_input(&end_date.get_untracked()),
            ) && ed < sd
            {
                end_date.set(format_date_input(sd));
            }
        },
    );
    let reminder_bind = Binding::controlled(
        Signal::derive_local(move || alarms.with(|items| reminder_quick_value(items))),
        move |key: String| apply_reminder_quick(alarms, &key),
    );
    let scope_options = Signal::derive_local(|| {
        vec![
            SegmentedOption::new("occurrence", text("cal-ed-this-occ")),
            SegmentedOption::new("following", text("cal-ed-following")),
            SegmentedOption::new("series", text("cal-ed-entire-series")),
        ]
    });
    let tab_bind = Binding::controlled(
        Signal::derive_local(move || active_tab.get()),
        move |val: String| active_tab.set(val),
    );
    let adv_badge = Signal::derive_local(move || {
        let count = attendees.with(Vec::len);
        (count > 0).then(|| count.to_string())
    });
    let categories_bind = Binding::controlled(
        Signal::derive_local(move || categories.get()),
        move |next: Vec<String>| categories.set(next),
    );

    view! {
        ModalDialog(open = controller.editor_open, size = DialogSize::Md, generation = controller.editor_gen, disabled = confirm_disabled, on_decision = on_decision) {
            DialogHeader { DialogTitle { {move || dialog_title.get()} } }
            box(class = "cal-ed-tabs-wrap") {
                Tabs(
                    value = tab_bind,
                    label = text("cal-edit-event"),
                    class = "cal-ed-tabs",
                ) {
                    TabsList(variant = TabsVariant::Segmented, size = TabsSize::Sm, full_width = true) {
                        TabsTrigger(value = "basic") { {move || text("cal-ed-tab-basic")} }
                        TabsTrigger(value = "advanced", badge = adv_badge) {
                            {move || text("cal-ed-tab-advanced")}
                        }
                    }
                }
            }
            scroll(class = "cal-ed-scroll") {
                column(class = "cal-ed-body") {
                    {move || {
                        if active_tab.get() == "advanced" {
                            return AnyView::new(view! {
                                column(class = "cal-ed-tab-panel") {
                                    {attendees_editor::render_attendees_editor(attendees)}
                                    column(class = "cal-ed-field") {
                                        text(class = "cal-ed-label") { {text("cal-ed-conf-url")} }
                                        InputField(value = bind_str(conference_url), compact = true, leading_icon = IconName::Video, placeholder = Signal::stored_local("https://meet.gandesktop.org/…".to_owned()), label = Signal::derive_local(|| text("cal-ed-conf-url")))
                                    }
                                    column(class = "cal-ed-field") {
                                        text(class = "cal-ed-label") { {text("cal-ed-timezone")} }
                                        SearchChoiceField(value = bind_str(tz_choice), options = Signal::derive_local(tz_options), label = Signal::derive_local(|| text("cal-ed-timezone")))
                                    }
                                    {alarms_editor::render_alarms_editor(alarms)}
                                    column(class = "cal-ed-field") {
                                        text(class = "cal-ed-label") { {text("cal-ed-categories")} }
                                        TagsInputField(values = categories_bind, compact = true, placeholder = Signal::derive_local(|| text("cal-ed-categories-ph")), label = Signal::derive_local(|| text("cal-ed-categories")))
                                    }
                                }
                            });
                        }
                        AnyView::new(view! {
                            column(class = "cal-ed-tab-panel") {
                                {move || {
                                    if !is_recurring_edit.get() { return AnyView::new(()); }
                                    AnyView::new(view! {
                                        column(class = "cal-ed-field") {
                                            text(class = "cal-ed-label") { {text("cal-ed-apply-to")} }
                                            SegmentedControl(options = scope_options, value = Signal::derive_local(move || scope_choice.get()), size = SegmentedSize::Sm, on_change = UnsyncCallback::new(move |val: String| scope_choice.set(val)))
                                        }
                                    })
                                }}
                                column(class = "cal-ed-field") {
                                    text(class = "cal-ed-label") { {move || text("cal-ed-title")} }
                                    InputField(node_ref = title_ref, value = bind_str(title), compact = true, placeholder = Signal::derive_local(|| text("cal-ed-title-ph")), label = Signal::derive_local(|| text("cal-ed-title")))
                                }
                                row(class = "cal-ed-split") {
                                    column(class = "cal-ed-field cal-ed-flex") {
                                        text(class = "cal-ed-label") { {move || text("cal-ed-calendar")} }
                                        SelectField(
                                            value = bind_str(calendar_id),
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
                                    column(class = "cal-ed-field cal-ed-flex") {
                                        text(class = "cal-ed-label") { {move || text("cal-ed-repeat")} }
                                        SelectField(
                                            value = bind_str(repeat_choice),
                                            compact = true,
                                            options = Signal::derive_local(|| {
                                                REPEAT_OPTIONS
                                                    .iter()
                                                    .map(|&(val, key)| SelectOption::new(val, text(key)))
                                                    .collect::<Vec<_>>()
                                            }),
                                        )
                                    }
                                }
                                {move || if repeat_choice.get() == "custom" { recurrence_editor::render_custom_recurrence(custom_form) } else { AnyView::new(()) }}
                                {render_time_card(controller, ts, allday_bind, show_free_slots, conflict_title)}
                                row(class = "cal-ed-split") {
                                    column(class = "cal-ed-field cal-ed-flex") {
                                        text(class = "cal-ed-label") { {move || text("cal-ed-location")} }
                                        InputField(value = bind_str(location), compact = true, placeholder = Signal::derive_local(|| text("cal-ed-location-ph")), label = Signal::derive_local(|| text("cal-ed-location")))
                                    }
                                    column(class = "cal-ed-field cal-ed-flex") {
                                        text(class = "cal-ed-label") { {move || text("cal-ed-reminder")} }
                                        SelectField(
                                            value = reminder_bind,
                                            compact = true,
                                            options = Signal::derive_local(|| {
                                                REMINDER_QUICK_OPTIONS
                                                    .iter()
                                                    .map(|&(val, key)| SelectOption::new(val, text(key)))
                                                    .collect::<Vec<_>>()
                                            }),
                                        )
                                    }
                                }
                                column(class = "cal-ed-field") {
                                    text(class = "cal-ed-label") { {text("cal-notes")} }
                                    TextareaField(class = "cal-ed-notes", value = bind_str(description), placeholder = text("cal-ed-notes-ph"), label = text("cal-notes"))
                                }
                            }
                        })
                    }}
                }
            }
            DialogFooter {
                DialogActions(primary_label = Signal::derive_local(|| text("cal-save")), cancel_label = Signal::derive_local(|| text("cal-cancel")), disabled = confirm_disabled)
            }
        }
    }
}
