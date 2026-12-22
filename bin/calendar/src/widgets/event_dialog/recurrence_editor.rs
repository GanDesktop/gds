//! Custom RFC 5545 / RFC 7529 (`RSCALE`) recurrence rule builder for [`super::EventEditorDialog`].

use chrono::NaiveDate;
use gds::{
    i18n::text_untracked as text,
    ui::{
        SegmentedControlProps, SegmentedOption, SegmentedSize, SelectFieldProps, SelectOption,
        ToggleGroupProps, ToggleGroupSelection, ToggleOption, ToggleSwitchProps, ToggleSwitchSize,
        field::{DatePickerFieldProps, NumberInputFieldProps},
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::Binding;

use crate::entities::{CustomEnd, CustomFreq, CustomRecurrenceForm, RscaleCalendar, SkipPolicy};

type FormSig = RwSignal<CustomRecurrenceForm, LocalStorage>;

const WEEKDAYS: &[(&str, &str)] = &[
    ("MO", "Mon"),
    ("TU", "Tue"),
    ("WE", "Wed"),
    ("TH", "Thu"),
    ("FR", "Fri"),
    ("SA", "Sat"),
    ("SU", "Sun"),
];
const ORDINALS: &[(&str, &str)] = &[
    ("1", "1st"),
    ("2", "2nd"),
    ("3", "3rd"),
    ("4", "4th"),
    ("-1", "Last"),
];
const RSCALES: &[(&str, &str)] = &[
    ("gregorian", "Gregorian"),
    ("chinese", "Chinese lunar"),
    ("hebrew", "Hebrew"),
    ("islamic", "Islamic"),
    ("japanese", "Japanese"),
    ("persian", "Persian"),
];
const SKIPS: &[(&str, &str)] = &[
    ("omit", "OMIT"),
    ("backward", "BACKWARD"),
    ("forward", "FORWARD"),
];
const FREQS: &[(&str, &str)] = &[
    ("daily", "cal-rr-daily"),
    ("weekly", "cal-rr-weekly"),
    ("monthly", "cal-rr-monthly"),
    ("yearly", "cal-rr-yearly"),
];
const ENDS: &[(&str, &str)] = &[
    ("never", "cal-rr-never"),
    ("count", "cal-rr-count"),
    ("until", "cal-rr-until"),
];

fn fbind(
    form: FormSig,
    get: fn(&CustomRecurrenceForm) -> String,
    set: fn(&mut CustomRecurrenceForm, String),
) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || form.with(get)), move |v| {
        form.update(|f| set(f, v))
    })
}

fn select_col(
    key: &'static str,
    value: Binding<String>,
    opts: &'static [(&'static str, &'static str)],
    i18n: bool,
) -> AnyView {
    let options = Signal::derive_local(move || {
        opts.iter()
            .map(|&(v, l)| SelectOption::new(v, if i18n { text(l) } else { l.to_owned() }))
            .collect::<Vec<_>>()
    });
    AnyView::new(view! {
        column(class = "cal-ed-field cal-ed-flex") {
            text(class = "cal-ed-label") { {move || text(key)} }
            SelectField(value = value, compact = true, options = options)
        }
    })
}

fn number_col(
    cls: &'static str,
    key: &'static str,
    value: Binding<f64>,
    min: f64,
    max: f64,
) -> AnyView {
    AnyView::new(view! {
        column(class = cls) {
            text(class = "cal-ed-label") { {move || text(key)} }
            NumberInputField(
                value = value,
                min = min,
                max = max,
                step = 1.0,
                compact = true,
                label = Signal::derive_local(move || text(key)),
            )
        }
    })
}

fn set_rscale(f: &mut CustomRecurrenceForm, v: String) {
    if let Ok(s) = RscaleCalendar::parse(&v) {
        f.rscale = s;
        if !s.is_non_gregorian() {
            f.leap_month = false;
        }
    }
}

fn set_end_kind(f: &mut CustomRecurrenceForm, v: String) {
    f.end = match v.as_str() {
        "count" => CustomEnd::Count(10),
        "until" => {
            CustomEnd::Until(NaiveDate::from_ymd_opt(2027, 12, 31).unwrap_or(NaiveDate::MIN))
        }
        _ => CustomEnd::Never,
    };
}

fn get_ord_n(f: &CustomRecurrenceForm) -> String {
    f.monthly_ordinal
        .as_ref()
        .map_or("1".into(), |(n, _)| n.to_string())
}

fn set_ord_n(f: &mut CustomRecurrenceForm, v: String) {
    if let Ok(n) = v.parse::<i8>() {
        let d = f
            .monthly_ordinal
            .as_ref()
            .map_or_else(|| "MO".into(), |(_, d)| d.clone());
        f.monthly_ordinal = Some((n, d));
    }
}

fn get_ord_d(f: &CustomRecurrenceForm) -> String {
    f.monthly_ordinal
        .as_ref()
        .map_or_else(|| "MO".into(), |(_, d)| d.clone())
}

fn set_ord_d(f: &mut CustomRecurrenceForm, v: String) {
    f.monthly_ordinal = Some((f.monthly_ordinal.as_ref().map_or(1, |(n, _)| *n), v));
}

fn get_end_kind(f: &CustomRecurrenceForm) -> String {
    match f.end {
        CustomEnd::Never => "never",
        CustomEnd::Count(_) => "count",
        CustomEnd::Until(_) => "until",
    }
    .into()
}

fn render_freq_body(form: FormSig) -> AnyView {
    let month_day = Binding::controlled(
        Signal::derive_local(move || f64::from(form.with(|f| f.month_day.unwrap_or(1)))),
        move |v: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let day = (v.round() as u8).clamp(1, 31);
            form.update(|f| f.month_day = Some(day));
        },
    );
    let month = Binding::controlled(
        Signal::derive_local(move || f64::from(form.with(|f| f.month.unwrap_or(1)))),
        move |v: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let mo = (v.round() as u8).clamp(1, 13);
            form.update(|f| f.month = Some(mo));
        },
    );
    let weekdays_bind = Binding::controlled(
        Signal::derive_local(move || {
            form.with(|f| {
                f.weekdays
                    .iter()
                    .map(|d| d.to_ascii_uppercase())
                    .collect::<Vec<_>>()
            })
        }),
        move |next: Vec<String>| form.update(|f| f.weekdays = next),
    );
    let weekday_opts = Signal::stored_local(
        WEEKDAYS
            .iter()
            .map(|&(code, lbl)| ToggleOption::new(code, lbl))
            .collect::<Vec<_>>(),
    );
    let ord_n = fbind(form, get_ord_n, set_ord_n);
    let ord_d = fbind(form, get_ord_d, set_ord_d);
    let leap = Binding::controlled(
        Signal::derive_local(move || form.with(|f| f.leap_month)),
        move |v| form.update(|f| f.leap_month = v),
    );
    let mode = Signal::derive_local(move || {
        if form.with(|f| f.monthly_ordinal.is_some()) {
            "ordinal"
        } else {
            "day"
        }
        .to_owned()
    });
    let mode_opts = Signal::derive_local(|| {
        vec![
            SegmentedOption::new("day", text("cal-rr-day-of-month")),
            SegmentedOption::new("ordinal", text("cal-rr-ordinal")),
        ]
    });

    AnyView::new(view! {
        box {
            {move || match form.with(|f| f.freq) {
                CustomFreq::Daily => AnyView::new(()),
                CustomFreq::Weekly => AnyView::new(view! {
                    column(class = "cal-ed-field") {
                        text(class = "cal-ed-label") { {text("cal-rr-weekdays")} }
                        ToggleGroup(
                            values = weekdays_bind,
                            selection = ToggleGroupSelection::Multiple,
                            options = weekday_opts,
                            label = text("cal-rr-weekdays"),
                        )
                    }
                }),
                CustomFreq::Monthly => {
                    let body = if form.with(|f| f.monthly_ordinal.is_some()) {
                        AnyView::new(view! { row(class = "cal-ed-split") { {select_col("cal-rr-ordinal", ord_n, ORDINALS, false)} {select_col("cal-rr-weekdays", ord_d, WEEKDAYS, false)} } })
                    } else {
                        number_col("cal-ed-field cal-ed-num-col", "cal-rr-day-of-month", month_day, 1.0, 31.0)
                    };
                    AnyView::new(view! {
                        column(class = "cal-ed-field") {
                            SegmentedControl(options = mode_opts, value = mode, size = SegmentedSize::Sm, on_change = UnsyncCallback::new(move |m: String| form.update(|f| {
                                if m == "ordinal" { f.monthly_ordinal.get_or_insert((1, "MO".into())); } else { f.monthly_ordinal = None; f.month_day.get_or_insert(1); }
                            })))
                            box { {body} }
                        }
                    })
                }
                CustomFreq::Yearly => {
                    let leap_ui = form.with(|f| f.rscale.is_non_gregorian()).then(|| AnyView::new(view! {
                        row(class = "cal-ed-switch-col") {
                            text(class = "cal-ed-label") { {text("cal-rr-leap")} }
                            ToggleSwitch(checked = leap, size = ToggleSwitchSize::Sm, label = text("cal-rr-leap"))
                        }
                    }));
                    AnyView::new(view! {
                        row(class = "cal-ed-split") {
                            {number_col("cal-ed-field cal-ed-flex", "cal-rr-month", month, 1.0, 13.0)}
                            {number_col("cal-ed-field cal-ed-flex", "cal-rr-day-of-month", month_day, 1.0, 31.0)}
                            {leap_ui}
                        }
                    })
                }
            }}
        }
    })
}

pub(super) fn render_custom_recurrence(form: FormSig) -> AnyView {
    let rscale = fbind(
        form,
        |f| f.rscale.as_ical().to_ascii_lowercase(),
        set_rscale,
    );
    let skip = fbind(
        form,
        |f| f.skip.as_ical().to_ascii_lowercase(),
        |f, v| {
            if let Ok(s) = SkipPolicy::parse(&v) {
                f.skip = s;
            }
        },
    );
    let freq = fbind(
        form,
        |f| f.freq.as_ical().to_ascii_lowercase(),
        |f, v| {
            if let Some(fq) = CustomFreq::from_ical(&v) {
                f.freq = fq;
            }
        },
    );
    let interval = Binding::controlled(
        Signal::derive_local(move || f64::from(form.with(|f| f.interval.max(1)))),
        move |v: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let next = (v.round() as u16).clamp(1, 999);
            form.update(|f| f.interval = next);
        },
    );
    let end_kind = fbind(form, get_end_kind, set_end_kind);
    let count = Binding::controlled(
        Signal::derive_local(move || {
            f64::from(form.with(|f| match f.end {
                CustomEnd::Count(n) => n.max(1),
                _ => 10,
            }))
        }),
        move |v: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let next = (v.round() as u32).clamp(1, 9999);
            form.update(|f| f.end = CustomEnd::Count(next));
        },
    );
    let until_bind = Binding::controlled(
        Signal::derive_local(move || {
            form.with(|f| match f.end {
                CustomEnd::Until(d) => d,
                _ => NaiveDate::from_ymd_opt(2027, 12, 31).unwrap_or(NaiveDate::MIN),
            })
        }),
        move |d: NaiveDate| form.update(|f| f.end = CustomEnd::Until(d)),
    );

    AnyView::new(view! {
        column(class = "cal-ed-rrule-box") {
            row(class = "cal-ed-split") {
                {select_col("cal-rr-rscale", rscale, RSCALES, false)}
                {move || if form.with(|f| f.rscale.is_non_gregorian()) { select_col("cal-rr-skip", skip, SKIPS, false) } else { AnyView::new(()) }}
            }
            row(class = "cal-ed-split") {
                {select_col("cal-rr-freq", freq, FREQS, true)}
                {number_col("cal-ed-field cal-ed-num-col", "cal-rr-interval", interval, 1.0, 999.0)}
            }
            {render_freq_body(form)}
            row(class = "cal-ed-split") {
                {select_col("cal-rr-end", end_kind, ENDS, true)}
                {move || match form.with(|f| f.end.clone()) {
                    CustomEnd::Never => AnyView::new(()),
                    CustomEnd::Count(_) => number_col("cal-ed-field cal-ed-num-col", "cal-rr-count", count, 1.0, 9999.0),
                    CustomEnd::Until(_) => AnyView::new(view! {
                        column(class = "cal-ed-field cal-ed-flex") {
                            text(class = "cal-ed-label") { {move || text("cal-rr-until")} }
                            DatePickerField(
                                value = until_bind,
                                compact = true,
                                label = Signal::derive_local(|| text("cal-rr-until")),
                            )
                        }
                    }),
                }}
            }
            text(class = "cal-ed-rrule-preview cal-tabular") {
                {move || format!("RRULE:{}", form.with(CustomRecurrenceForm::to_rrule_string))}
            }
        }
    })
}
