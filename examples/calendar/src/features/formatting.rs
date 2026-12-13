//! Domain-typed formatting, palette, and tooltip helpers bridging `entities` with pure `shared` utilities.

use chrono_tz::Tz;

use crate::{
    entities::{EventOccurrence, OccurrenceSpan, PaletteRole, Rgb, WeekStart},
    shared::{
        palette::{rgb_block_fill, rgb_border, rgb_hex},
        time::{
            format_all_day_summary, format_secondary_tz_range, format_timed_summary,
            weekday_initials as raw_weekday_initials,
            weekday_short_headers as raw_weekday_short_headers,
        },
    },
};

pub const PRESET_COLORS: &[(PaletteRole, &str, Rgb)] = &[
    (
        PaletteRole::Blue,
        "Blue",
        Rgb {
            r: 0x3B,
            g: 0x82,
            b: 0xF6,
        },
    ),
    (
        PaletteRole::Teal,
        "Teal",
        Rgb {
            r: 0x14,
            g: 0xB8,
            b: 0xA6,
        },
    ),
    (
        PaletteRole::Green,
        "Green",
        Rgb {
            r: 0x22,
            g: 0xC5,
            b: 0x5E,
        },
    ),
    (
        PaletteRole::Amber,
        "Amber",
        Rgb {
            r: 0xF5,
            g: 0x9E,
            b: 0x0B,
        },
    ),
    (
        PaletteRole::Orange,
        "Orange",
        Rgb {
            r: 0xF9,
            g: 0x73,
            b: 0x16,
        },
    ),
    (
        PaletteRole::Red,
        "Red",
        Rgb {
            r: 0xEF,
            g: 0x44,
            b: 0x44,
        },
    ),
    (
        PaletteRole::Pink,
        "Pink",
        Rgb {
            r: 0xEC,
            g: 0x48,
            b: 0x99,
        },
    ),
    (
        PaletteRole::Purple,
        "Purple",
        Rgb {
            r: 0x8B,
            g: 0x5C,
            b: 0xF6,
        },
    ),
    (
        PaletteRole::Graphite,
        "Graphite",
        Rgb {
            r: 0x64,
            g: 0x74,
            b: 0x8B,
        },
    ),
];

pub fn accent_css(color: Rgb) -> String {
    rgb_hex(color.r, color.g, color.b)
}

pub fn block_fill_css(color: Rgb, selected: bool, tentative: bool) -> String {
    rgb_block_fill(color.r, color.g, color.b, selected, tentative)
}

pub fn border_css(color: Rgb, selected: bool) -> String {
    rgb_border(color.r, color.g, color.b, selected)
}

pub fn weekday_short_headers(week_start: WeekStart) -> [&'static str; 7] {
    raw_weekday_short_headers(week_start == WeekStart::Sunday)
}

pub fn weekday_initials(week_start: WeekStart) -> [&'static str; 7] {
    raw_weekday_initials(week_start == WeekStart::Sunday)
}

pub fn format_span_summary(span: &OccurrenceSpan, use_24h: bool) -> String {
    match span {
        OccurrenceSpan::AllDay {
            start,
            end_exclusive,
        } => format_all_day_summary(*start, *end_exclusive),
        OccurrenceSpan::Timed { start, end } => {
            format_timed_summary(start.naive_local(), end.naive_local(), use_24h)
        }
    }
}

pub fn format_secondary_tz(span: &OccurrenceSpan, secondary: Tz, use_24h: bool) -> Option<String> {
    let OccurrenceSpan::Timed { start, end } = span else {
        return None;
    };
    Some(format_secondary_tz_range(*start, *end, secondary, use_24h))
}

/// Builds a concise multi-line tooltip summarizing Title, Time, Calendar, and optional Location.
pub fn event_tooltip_text(occ: &EventOccurrence, calendar_name: &str, use_24h: bool) -> String {
    let mut lines = vec![
        occ.event.summary.clone(),
        format_span_summary(&occ.span, use_24h),
        calendar_name.to_owned(),
    ];
    if !occ.event.location.trim().is_empty() {
        lines.push(occ.event.location.trim().to_owned());
    }
    lines.join("\n")
}
