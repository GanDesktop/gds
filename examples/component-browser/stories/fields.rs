//! Layer 4 Field stories: Input/Password, NumberInput, TimeField/DatePicker/TimePicker, TagsInput/Textarea.

use std::collections::HashSet;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::{
        DatePickerFieldProps, DateTimePickerFieldProps, HourCycle, InputFieldProps,
        MiniCalendarProps, MonthPickerProps, NumberInputFieldProps, PasswordFieldProps,
        TagsInputFieldProps, TextareaFieldProps, TimeFieldProps, TimePickerFieldProps,
        TimePrecision, YearPickerProps,
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::Binding;

use crate::stories::{StoryCtx, story_card};

fn bind_str(sig: RwSignal<String, LocalStorage>) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || sig.get()), move |v: String| {
        sig.set(v);
    })
}

pub fn render_input_and_password(ctx: StoryCtx) -> AnyView {
    let query = RwSignal::new_local("Wayland xdg-popup".to_owned());
    let email = RwSignal::new_local("invalid-email".to_owned());
    let secret = RwSignal::new_local("caldav-app-password".to_owned());
    let email_invalid = Signal::derive_local(move || {
        let v = email.get();
        !v.is_empty() && !v.contains('@')
    });

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "InputField (Clearable, Leading Icon & Validation)",
                "Single-line GDS text entry with live invalid state and one-click clear button.",
                AnyView::new(view! {
                    row(class = "cb-field-grid") {
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"Search input (clearable)"} }
                            InputField(
                                value = bind_str(query),
                                compact = true,
                                clearable = true,
                                leading_icon = IconName::Search,
                                placeholder = Signal::stored_local("Search…".to_owned()),
                                label = Signal::stored_local("Search".to_owned()),
                                on_clear = UnsyncCallback::new(move |()| {
                                    query.set(String::new());
                                    ctx.log("Cleared search input");
                                }),
                            )
                        }
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"Email (shows invalid border without @)"} }
                            InputField(
                                value = bind_str(email),
                                compact = true,
                                invalid = email_invalid,
                                leading_icon = IconName::User,
                                placeholder = Signal::stored_local("you@example.com".to_owned()),
                                label = Signal::stored_local("Email".to_owned()),
                            )
                        }
                    }
                }),
            )}
            {story_card(
                "PasswordField",
                "Masked secret input with reveal/hide toggle preserving caret and undo history.",
                AnyView::new(view! {
                    column(class = "cb-field-cell") {
                        text(class = "cb-field-label") { {"CalDAV Password"} }
                        PasswordField(
                            value = bind_str(secret),
                            compact = true,
                            placeholder = Signal::stored_local("Enter password…".to_owned()),
                            label = Signal::stored_local("CalDAV Password".to_owned()),
                        )
                    }
                }),
            )}
        }
    })
}

pub fn render_number_input(ctx: StoryCtx) -> AnyView {
    let interval = RwSignal::new_local(15.0_f64);
    let opacity = RwSignal::new_local(0.95_f64);
    let budget = RwSignal::new_local(250.0_f64);

    let int_bind = Binding::controlled(
        Signal::derive_local(move || interval.get()),
        move |v: f64| {
            interval.set(v);
            ctx.log(format!("Refresh interval → {v:.0} min"));
        },
    );
    let op_bind = Binding::controlled(
        Signal::derive_local(move || opacity.get()),
        move |v: f64| {
            opacity.set(v);
            ctx.log(format!("Surface opacity → {v:.2}"));
        },
    );
    let budget_bind =
        Binding::controlled(Signal::derive_local(move || budget.get()), move |v: f64| {
            budget.set(v);
            ctx.log(format!("Budget → ${v:.2}"));
        });

    AnyView::new(view! {
        {story_card(
            "NumberInputField (Steppers, Precision, Clamping & Affixes)",
            "Supports −/+ clicks, Up/Down (1×), PageUp/PageDown (10×), and Home/End (min/max).",
            AnyView::new(view! {
                row(class = "cb-field-grid") {
                    column(class = "cb-field-cell") {
                        text(class = "cb-field-label") { {"Refresh Interval (1..1440, step 5)"} }
                        NumberInputField(
                            value = int_bind,
                            min = 1.0,
                            max = 1440.0,
                            step = 5.0,
                            suffix = Signal::stored_local("min".to_owned()),
                            compact = true,
                            label = Signal::stored_local("Refresh interval".to_owned()),
                        )
                    }
                    column(class = "cb-field-cell") {
                        text(class = "cb-field-label") { {"Opacity (0.00..1.00, step 0.05)"} }
                        NumberInputField(
                            value = op_bind,
                            min = 0.0,
                            max = 1.0,
                            step = 0.05,
                            precision = 2,
                            compact = true,
                            label = Signal::stored_local("Opacity".to_owned()),
                        )
                    }
                    column(class = "cb-field-cell") {
                        text(class = "cb-field-label") { {"Budget (prefix $, step 25)"} }
                        NumberInputField(
                            value = budget_bind,
                            min = 0.0,
                            max = 10_000.0,
                            step = 25.0,
                            precision = 2,
                            prefix = Signal::stored_local("$".to_owned()),
                            compact = true,
                            label = Signal::stored_local("Budget".to_owned()),
                        )
                    }
                }
            }),
        )}
    })
}

pub fn render_time_and_date_pickers(ctx: StoryCtx) -> AnyView {
    let seg_24 = RwSignal::new_local(NaiveTime::from_hms_opt(14, 30, 0).expect("valid 14:30:00"));
    let seg_12 = RwSignal::new_local(NaiveTime::from_hms_opt(9, 15, 45).expect("valid 09:15:45"));
    let picked_date =
        RwSignal::new_local(NaiveDate::from_ymd_opt(2026, 12, 22).expect("valid 2026-12-22"));
    let picked_time =
        RwSignal::new_local(NaiveTime::from_hms_opt(10, 30, 0).expect("valid 10:30:00"));

    let seg_24_bind = Binding::controlled(
        Signal::derive_local(move || seg_24.get()),
        move |t: NaiveTime| {
            seg_24.set(t);
            ctx.log(format!("TimeField (24h) → {}", t.format("%H:%M")));
        },
    );
    let seg_12_bind = Binding::controlled(
        Signal::derive_local(move || seg_12.get()),
        move |t: NaiveTime| {
            seg_12.set(t);
            ctx.log(format!("TimeField (12h) → {}", t.format("%H:%M:%S")));
        },
    );
    let date_bind = Binding::controlled(
        Signal::derive_local(move || picked_date.get()),
        move |d: NaiveDate| {
            picked_date.set(d);
            ctx.log(format!("DatePickerField → {d}"));
        },
    );
    let time_bind = Binding::controlled(
        Signal::derive_local(move || picked_time.get()),
        move |t: NaiveTime| {
            picked_time.set(t);
            ctx.log(format!("TimePickerField → {}", t.format("%H:%M")));
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "TimeField (Segmented Keyboard Editor)",
                "Click a segment or use Left/Right arrows, digits, and Up/Down stepping (GPUI Kit TimeField).",
                AnyView::new(view! {
                    row(class = "cb-field-grid") {
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"24-Hour (HH:MM)"} }
                            TimeField(
                                value = seg_24_bind,
                                hour_cycle = HourCycle::H23,
                                precision = TimePrecision::Minute,
                                compact = true,
                                label = Signal::stored_local("Start time 24h".to_owned()),
                            )
                        }
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"12-Hour with Seconds (HH:MM:SS AM/PM)"} }
                            TimeField(
                                value = seg_12_bind,
                                hour_cycle = HourCycle::H12,
                                precision = TimePrecision::Second,
                                compact = true,
                                label = Signal::stored_local("Start time 12h".to_owned()),
                            )
                        }
                    }
                }),
            )}
            {story_card(
                "DatePickerField & TimePickerField (Floating Popovers)",
                "Editable combobox date/time pickers with calendar grid, year selector, and duration hints.",
                AnyView::new(view! {
                    row(class = "cb-field-grid") {
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"Date"} }
                            DatePickerField(
                                value = date_bind,
                                compact = true,
                                label = Signal::stored_local("Date".to_owned()),
                            )
                        }
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"Time (with duration hints from 09:00)"} }
                            TimePickerField(
                                value = time_bind,
                                compact = true,
                                reference_start = Signal::stored_local(NaiveTime::from_hms_opt(9, 0, 0)),
                                label = Signal::stored_local("Time".to_owned()),
                            )
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_calendar_pickers(ctx: StoryCtx) -> AnyView {
    let dt = RwSignal::new_local(NaiveDateTime::new(
        NaiveDate::from_ymd_opt(2026, 12, 22).expect("valid date"),
        NaiveTime::from_hms_opt(15, 0, 0).expect("valid time"),
    ));
    let mini_selected = RwSignal::new_local(NaiveDate::from_ymd_opt(2026, 12, 22));
    let mini_month =
        RwSignal::new_local(NaiveDate::from_ymd_opt(2026, 12, 1).expect("valid month"));
    let week_mode = RwSignal::new_local(false);
    let picked_ym = RwSignal::new_local((2026_i32, 12_u32));
    let picked_yr = RwSignal::new_local(2026_i32);

    let dt_bind = Binding::controlled(
        Signal::derive_local(move || dt.get()),
        move |next: NaiveDateTime| {
            dt.set(next);
            ctx.log(format!(
                "DateTimePickerField → {}",
                next.format("%Y-%m-%d %H:%M")
            ));
        },
    );
    let month_bind = Binding::controlled(
        Signal::derive_local(move || mini_month.get()),
        move |next: NaiveDate| mini_month.set(next),
    );
    let marked = Signal::stored_local(
        [18, 22, 24, 25, 29]
            .into_iter()
            .filter_map(|d| NaiveDate::from_ymd_opt(2026, 12, d))
            .collect::<HashSet<_>>(),
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "DateTimePickerField (Unified Date + Segmented Time)",
                "Combines DatePickerField and keyboard-segmented TimeField over a single NaiveDateTime binding.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        DateTimePickerField(
                            value = dt_bind,
                            compact = true,
                            label = Signal::stored_local("Due date and time".to_owned()),
                        )
                        box(class = "cb-readout") {
                            {move || format!("NaiveDateTime: {}", dt.get().format("%Y-%m-%d %H:%M"))}
                        }
                    }
                }),
            )}
            {story_card(
                "Standalone MiniCalendar, MonthPicker & YearPicker",
                "Reusable calendar grids with ISO week numbers, busy-day dot markers, week-row mode, and decade navigation.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                on:click = move |_| {
                                    week_mode.update(|w| *w = !*w);
                                    ctx.log(format!("MiniCalendar week_mode → {}", week_mode.get_untracked()));
                                },
                            ) {
                                {move || if week_mode.get() { "Highlight: Whole Week" } else { "Highlight: Single Day" }}
                            }
                            box(class = "cb-readout") {
                                {move || {
                                    let d = mini_selected
                                        .get()
                                        .map(|x| x.to_string())
                                        .unwrap_or_else(|| "none".to_owned());
                                    let (y, m) = picked_ym.get();
                                    format!("Day: {d} · Month: {y}-{m:02} · Year: {}", picked_yr.get())
                                }}
                            }
                        }
                        row(class = "cb-row cb-row--stretch") {
                            box(class = "cb-picker-box") {
                                {move || {
                                    let wm = week_mode.get();
                                    AnyView::new(view! {
                                        MiniCalendar(
                                            selected = Signal::derive_local(move || mini_selected.get()),
                                            view_month = month_bind,
                                            today = Signal::stored_local(NaiveDate::from_ymd_opt(2026, 12, 22).expect("valid")),
                                            show_week_numbers = true,
                                            week_mode = wm,
                                            marked_dates = marked,
                                            on_select = UnsyncCallback::new(move |d: NaiveDate| {
                                                mini_selected.set(Some(d));
                                                if let Some(first) = NaiveDate::from_ymd_opt(d.year(), d.month(), 1) {
                                                    mini_month.set(first);
                                                }
                                                ctx.log(format!("MiniCalendar selected → {d}"));
                                            }),
                                        )
                                    })
                                }}
                            }
                            box(class = "cb-picker-box") {
                                MonthPicker(
                                    selected = Signal::derive_local(move || Some(picked_ym.get())),
                                    on_select = UnsyncCallback::new(move |ym: (i32, u32)| {
                                        picked_ym.set(ym);
                                        ctx.log(format!("MonthPicker → {}-{:02}", ym.0, ym.1));
                                    }),
                                )
                            }
                            box(class = "cb-picker-box") {
                                YearPicker(
                                    selected = Signal::derive_local(move || Some(picked_yr.get())),
                                    on_select = UnsyncCallback::new(move |yr: i32| {
                                        picked_yr.set(yr);
                                        ctx.log(format!("YearPicker → {yr}"));
                                    }),
                                )
                            }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_tags_and_textarea(ctx: StoryCtx) -> AnyView {
    let tags = RwSignal::new_local(vec![
        "Design".to_owned(),
        "Wayland".to_owned(),
        "Release 0.1".to_owned(),
    ]);
    let notes = RwSignal::new_local(
        "Supports multi-line notes, Ctrl+A/C/V, undo/redo, and semantic focus borders.".to_owned(),
    );

    let tags_bind = Binding::controlled(
        Signal::derive_local(move || tags.get()),
        move |next: Vec<String>| {
            ctx.log(format!("Tags ({}) → {}", next.len(), next.join(", ")));
            tags.set(next);
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "TagsInputField",
                "Type a tag and press Enter or comma (`,`) to commit; press Backspace on empty input to remove the last chip.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        TagsInputField(
                            values = tags_bind,
                            compact = true,
                            placeholder = Signal::stored_local("Add category and press Enter…".to_owned()),
                            label = Signal::stored_local("Categories".to_owned()),
                        )
                        box(class = "cb-readout") {
                            {move || format!("Committed tags: [{}]", tags.get().join(", "))}
                        }
                    }
                }),
            )}
            {story_card(
                "TextareaField",
                "Multi-line text area with GDS surface border and accessible labeling.",
                AnyView::new(view! {
                    TextareaField(
                        value = bind_str(notes),
                        label = "Notes".to_owned(),
                        placeholder = "Write meeting notes…".to_owned(),
                    )
                }),
            )}
        }
    })
}
