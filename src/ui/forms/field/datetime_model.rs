//! Pure calendar/time parsing, localization formatting, grid layout, and slot generation
//! shared by [`super::DatePickerField`] and [`super::TimePickerField`].

use std::sync::LazyLock;

use chrono::{Datelike, Duration, NaiveDate, NaiveTime, Timelike, Weekday};
use zgui::reactive::prelude::With;

use crate::app::Gds;
use crate::i18n::{Catalog, FluentArgs, Language};

/// First day of each calendar row in [`super::DatePickerField`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeekStartDay {
    #[default]
    Monday,
    Sunday,
}

/// One cell in a 6×7 calendar month grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalendarDayCell {
    pub date: NaiveDate,
    pub in_month: bool,
}

/// One selectable row in [`super::TimePickerField`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeSlotOption {
    pub time: NaiveTime,
    pub label: String,
    pub duration_hint: Option<String>,
}

/// Order of month and year selectors in calendar headers, inferred from `datetime-month-year`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MonthYearOrder {
    MonthFirst,
    YearFirst,
}

static DEFAULT_ENGLISH_CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    Catalog::new(Language::English, &[]).expect("bundled English Fluent catalog is valid")
});

fn with_active_catalog<R>(f: impl FnOnce(&Catalog) -> R) -> R {
    if let Some(gds) = Gds::try_current() {
        gds.i18n().catalog().with(|catalog| f(catalog))
    } else {
        f(&DEFAULT_ENGLISH_CATALOG)
    }
}

const MONTH_FULL_KEYS: [&str; 12] = [
    "datetime-month-full-1",
    "datetime-month-full-2",
    "datetime-month-full-3",
    "datetime-month-full-4",
    "datetime-month-full-5",
    "datetime-month-full-6",
    "datetime-month-full-7",
    "datetime-month-full-8",
    "datetime-month-full-9",
    "datetime-month-full-10",
    "datetime-month-full-11",
    "datetime-month-full-12",
];

const MONTH_SHORT_KEYS: [&str; 12] = [
    "datetime-month-short-1",
    "datetime-month-short-2",
    "datetime-month-short-3",
    "datetime-month-short-4",
    "datetime-month-short-5",
    "datetime-month-short-6",
    "datetime-month-short-7",
    "datetime-month-short-8",
    "datetime-month-short-9",
    "datetime-month-short-10",
    "datetime-month-short-11",
    "datetime-month-short-12",
];

const WEEKDAYS_MONDAY_FIRST: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

const WEEKDAYS_SUNDAY_FIRST: [Weekday; 7] = [
    Weekday::Sun,
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
];

fn weekday_short_key(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "datetime-weekday-short-mon",
        Weekday::Tue => "datetime-weekday-short-tue",
        Weekday::Wed => "datetime-weekday-short-wed",
        Weekday::Thu => "datetime-weekday-short-thu",
        Weekday::Fri => "datetime-weekday-short-fri",
        Weekday::Sat => "datetime-weekday-short-sat",
        Weekday::Sun => "datetime-weekday-short-sun",
    }
}

fn weekday_initial_key(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "datetime-weekday-initial-mon",
        Weekday::Tue => "datetime-weekday-initial-tue",
        Weekday::Wed => "datetime-weekday-initial-wed",
        Weekday::Thu => "datetime-weekday-initial-thu",
        Weekday::Fri => "datetime-weekday-initial-fri",
        Weekday::Sat => "datetime-weekday-initial-sat",
        Weekday::Sun => "datetime-weekday-initial-sun",
    }
}

fn lookup_month_key(keys: &[&'static str; 12], month: u32) -> Option<&'static str> {
    month
        .checked_sub(1)
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| keys.get(i).copied())
}

fn normalize_fullwidth(raw: &str) -> String {
    raw.chars()
        .map(|ch| match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            other => other,
        })
        .collect()
}

const ZH_WEEKDAYS: &[&str] = &[
    "星期一",
    "星期二",
    "星期三",
    "星期四",
    "星期五",
    "星期六",
    "星期日",
    "星期天",
    "周一",
    "周二",
    "周三",
    "周四",
    "周五",
    "周六",
    "周日",
    "周天",
];

fn strip_zh_weekday(raw: &str) -> &str {
    let mut s = raw.trim();
    for wd in ZH_WEEKDAYS {
        if let Some(rest) = s.strip_prefix(wd) {
            let trimmed = rest.trim_start();
            if trimmed.len() < rest.len() || trimmed.starts_with(',') {
                s = trimmed.trim_start_matches(',').trim_start();
                break;
            }
        }
    }
    for wd in ZH_WEEKDAYS {
        if let Some(rest) = s.strip_suffix(wd) {
            let trimmed = rest.trim_end();
            if trimmed.len() < rest.len() || trimmed.ends_with(',') {
                s = trimmed.trim_end_matches(',').trim_end();
                break;
            }
        }
    }
    s
}

fn is_four_ascii_digits(token: &str) -> bool {
    token.len() == 4 && token.bytes().all(|b| b.is_ascii_digit())
}

fn parse_english_month_date(trimmed: &str, reference: NaiveDate) -> Option<NaiveDate> {
    let tokens: Vec<&str> = trimmed
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
        .filter(|s| !s.is_empty())
        .collect();
    let tokens = match tokens.as_slice() {
        [first, rest @ ..] if first.parse::<Weekday>().is_ok() => rest,
        slice => slice,
    };
    match tokens {
        [first, second, year] if is_four_ascii_digits(year) => {
            let joined = format!("{first} {second} {year}");
            NaiveDate::parse_from_str(&joined, "%B %d %Y")
                .or_else(|_| NaiveDate::parse_from_str(&joined, "%d %B %Y"))
                .ok()
        }
        [month, day] => {
            let joined = format!("{month} {day} {}", reference.year());
            NaiveDate::parse_from_str(&joined, "%B %d %Y").ok()
        }
        _ => None,
    }
}

/// Parses flexible user-typed dates relative to `reference`.
///
/// Accepts `YYYY-MM-DD`, `YYYY/M/D`, `YYYY.M.D`, `YYYY年M月D日` (with optional Chinese weekday
/// annotations), English month-name dates (`"Fri, Jan 9, 2027"`, `"January 9, 2027"`,
/// `"9 Jan 2027"`, `"Jan 9"`), compact 8-digit `YYYYMMDD`, and month-day shorthands
/// (`M-D`, `M/D`, `M.D`, `M月D日`).
#[must_use]
pub fn parse_flexible_date(raw: &str, reference: NaiveDate) -> Option<NaiveDate> {
    let normalized = normalize_fullwidth(raw);
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(parsed) = parse_english_month_date(trimmed, reference) {
        return Some(parsed);
    }

    let cleaned = if trimmed.contains(['年', '月', '日']) {
        let stripped = strip_zh_weekday(trimmed);
        let without_day = stripped
            .strip_suffix('日')
            .or_else(|| stripped.strip_suffix('号'))
            .unwrap_or(stripped);
        without_day.replace(['年', '月'], "-")
    } else {
        trimmed.to_owned()
    };

    if cleaned.len() == 8 && cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDate::parse_from_str(&cleaned, "%Y%m%d").ok();
    }

    let unified = cleaned.replace(['/', '.'], "-");
    let parts: Vec<&str> = unified.split('-').map(str::trim).collect();
    match parts.as_slice() {
        [y, m, d] if is_four_ascii_digits(y) => {
            NaiveDate::parse_from_str(&format!("{y}-{m}-{d}"), "%Y-%m-%d").ok()
        }
        [m, d] => {
            NaiveDate::parse_from_str(&format!("{}-{m}-{d}", reference.year()), "%Y-%m-%d").ok()
        }
        _ => None,
    }
}

/// Parses flexible user-typed times in 24-hour, 12-hour AM/PM, or compact digit form.
///
/// Accepts `HH:MM`, `H:MM`, `H:M`, full-width `：`, 12-hour suffixes (`am`/`pm`/`a`/`p`),
/// compact 3–4 digits (`930`, `0640`, `1425`), and bare 1–2 digit hours (`9`, `14`).
#[must_use]
pub fn parse_flexible_time(raw: &str) -> Option<NaiveTime> {
    let normalized = normalize_fullwidth(raw).to_ascii_lowercase();
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (body, meridiem) = if let Some(rest) = trimmed.strip_suffix("am") {
        (rest.trim(), Some("am"))
    } else if let Some(rest) = trimmed.strip_suffix("pm") {
        (rest.trim(), Some("pm"))
    } else if let Some(rest) = trimmed.strip_suffix('a') {
        (rest.trim(), Some("am"))
    } else if let Some(rest) = trimmed.strip_suffix('p') {
        (rest.trim(), Some("pm"))
    } else {
        (trimmed, None)
    };
    if body.is_empty() {
        return None;
    }

    let (canonical, fmt_24h, fmt_12h) = if let Some((h, m)) = body.split_once(':') {
        (format!("{}:{}", h.trim(), m.trim()), "%H:%M", "%I:%M %p")
    } else if body.bytes().all(|b| b.is_ascii_digit()) {
        match body.len() {
            1 | 2 => (format!("{body}:00"), "%H:%M", "%I:%M %p"),
            3 => (format!("0{body}"), "%H%M", "%I%M %p"),
            4 => (body.to_owned(), "%H%M", "%I%M %p"),
            _ => return None,
        }
    } else {
        return None;
    };

    match meridiem {
        Some(ampm) => NaiveTime::parse_from_str(&format!("{canonical} {ampm}"), fmt_12h).ok(),
        None => NaiveTime::parse_from_str(&canonical, fmt_24h).ok(),
    }
}

/// Full localized month label from `catalog` (`"1月"`..`"12月"` in `zh-CN`, `"January"`..`"December"` in `en-US`).
#[must_use]
pub fn month_full_label_in(catalog: &Catalog, month: u32) -> String {
    lookup_month_key(&MONTH_FULL_KEYS, month)
        .map_or_else(String::new, |key| catalog.message(key, None))
}

/// Full localized month label in the active GDS locale (falls back to bundled `en-US` outside a `Gds` context).
#[must_use]
pub fn month_full_label(month: u32) -> String {
    with_active_catalog(|catalog| month_full_label_in(catalog, month))
}

/// Short localized month label from `catalog` (`"1月"`..`"12月"` in `zh-CN`, `"Jan"`..`"Dec"` in `en-US`).
#[must_use]
pub fn month_short_label_in(catalog: &Catalog, month: u32) -> String {
    lookup_month_key(&MONTH_SHORT_KEYS, month)
        .map_or_else(String::new, |key| catalog.message(key, None))
}

/// Short localized month label in the active GDS locale (falls back to bundled `en-US` outside a `Gds` context).
#[must_use]
pub fn month_short_label(month: u32) -> String {
    with_active_catalog(|catalog| month_short_label_in(catalog, month))
}

/// Formats a date for trigger display using `catalog` (`"2027年1月8日 周五"` or `"Fri, Jan 8, 2027"`).
#[must_use]
pub fn format_date_display_in(catalog: &Catalog, date: NaiveDate) -> String {
    let mut args = FluentArgs::new();
    args.set(
        "weekday",
        catalog.message(weekday_short_key(date.weekday()), None),
    );
    args.set("month", month_short_label_in(catalog, date.month()));
    args.set("month_num", date.month().to_string());
    args.set("day", date.day().to_string());
    args.set("year", date.year().to_string());
    catalog.message("datetime-date-display", Some(&args))
}

/// Formats a date for trigger display in the active GDS locale.
#[must_use]
pub fn format_date_display(date: NaiveDate) -> String {
    with_active_catalog(|catalog| format_date_display_in(catalog, date))
}

/// Formats a month-year heading using `catalog` (`"2027年1月"` or `"January 2027"`).
#[must_use]
pub fn format_month_year_in(catalog: &Catalog, year: i32, month: u32) -> String {
    let mut args = FluentArgs::new();
    args.set("year", year.to_string());
    args.set("month", month_full_label_in(catalog, month));
    args.set("month_num", month.to_string());
    catalog.message("datetime-month-year", Some(&args))
}

/// Formats a month-year heading in the active GDS locale.
#[must_use]
pub fn format_month_year(year: i32, month: u32) -> String {
    with_active_catalog(|catalog| format_month_year_in(catalog, year, month))
}

/// Infers whether month-year headings place the year before the month in `catalog`.
#[must_use]
pub(super) fn month_year_order_in(catalog: &Catalog) -> MonthYearOrder {
    let mut args = FluentArgs::new();
    args.set("year", "__Y__");
    args.set("month", "__M__");
    args.set("month_num", "__M__");
    let rendered = catalog.message("datetime-month-year", Some(&args));
    match (rendered.find("__Y__"), rendered.find("__M__")) {
        (Some(y), Some(m)) if y < m => MonthYearOrder::YearFirst,
        _ => MonthYearOrder::MonthFirst,
    }
}

/// Infers whether month-year headings place the year before the month in the active GDS locale.
#[must_use]
pub(super) fn month_year_order() -> MonthYearOrder {
    with_active_catalog(month_year_order_in)
}

/// Formats a single year cell or heading using `catalog` (`"2027年"` or `"2027"`).
#[must_use]
pub fn format_year_label_in(catalog: &Catalog, year: i32) -> String {
    let mut args = FluentArgs::new();
    args.set("year", year.to_string());
    catalog.message("datetime-year-label", Some(&args))
}

/// Formats a single year cell or heading in the active GDS locale.
#[must_use]
pub fn format_year_label(year: i32) -> String {
    with_active_catalog(|catalog| format_year_label_in(catalog, year))
}

/// Returns the 7 column header abbreviations from `catalog` ordered according to `week_start`.
#[must_use]
pub fn weekday_short_initials_in(catalog: &Catalog, week_start: WeekStartDay) -> [String; 7] {
    let order = match week_start {
        WeekStartDay::Monday => WEEKDAYS_MONDAY_FIRST,
        WeekStartDay::Sunday => WEEKDAYS_SUNDAY_FIRST,
    };
    order.map(|day| catalog.message(weekday_initial_key(day), None))
}

/// Returns the 7 column header abbreviations in the active GDS locale ordered according to `week_start`.
#[must_use]
pub fn weekday_short_initials(week_start: WeekStartDay) -> [String; 7] {
    with_active_catalog(|catalog| weekday_short_initials_in(catalog, week_start))
}

/// Formats a time in 24-hour (`"06:40"`) or 12-hour (`"6:40 AM"`, `"2:30 PM"`) form.
#[must_use]
pub fn format_time_display(time: NaiveTime, use_24h: bool) -> String {
    if use_24h {
        time.format("%H:%M").to_string()
    } else {
        time.format("%-I:%M %p").to_string()
    }
}

/// Formats a relative duration offset in minutes using `catalog` (`"30 min"` / `"30 分钟"`,
/// `"1 hr"` / `"1 小时"`, `"1.5 hrs"` / `"1.5 小时"`, `"1h 15m"` / `"1 小时 15 分"`).
#[must_use]
pub fn format_relative_duration_in(catalog: &Catalog, minutes: u32) -> String {
    let mut args = FluentArgs::new();
    if minutes < 60 {
        args.set("minutes", i64::from(minutes));
        return catalog.message("datetime-duration-minutes", Some(&args));
    }
    let hours = minutes / 60;
    let rem = minutes % 60;
    args.set("hours", i64::from(hours));
    if rem == 0 {
        catalog.message("datetime-duration-hours", Some(&args))
    } else if rem == 30 {
        catalog.message("datetime-duration-half-hours", Some(&args))
    } else {
        args.set("minutes", i64::from(rem));
        catalog.message("datetime-duration-hours-minutes", Some(&args))
    }
}

/// Formats a relative duration offset in minutes in the active GDS locale.
#[must_use]
pub fn format_relative_duration(minutes: u32) -> String {
    with_active_catalog(|catalog| format_relative_duration_in(catalog, minutes))
}

/// Shifts `(year, month)` by `delta` months, wrapping years cleanly.
#[must_use]
pub fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let clamped_month = month.clamp(1, 12);
    let total = i64::from(year) * 12 + i64::from(clamped_month - 1) + i64::from(delta);
    let next_year = total.div_euclid(12) as i32;
    let next_month = total.rem_euclid(12) as u32 + 1;
    (next_year, next_month)
}

/// Returns the number of days in `(year, month)`.
#[must_use]
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = shift_month(year, month, 1);
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|d| d.pred_opt())
        .map_or(30, |d| d.day())
}

/// Builds a fixed 42-cell (6×7) calendar grid covering `year`-`month` plus leading/trailing days.
#[must_use]
pub fn build_month_cells(year: i32, month: u32, week_start: WeekStartDay) -> Vec<CalendarDayCell> {
    let clamped_month = month.clamp(1, 12);
    let Some(first) = NaiveDate::from_ymd_opt(year, clamped_month, 1) else {
        return Vec::new();
    };
    let leading = match week_start {
        WeekStartDay::Monday => first.weekday().num_days_from_monday(),
        WeekStartDay::Sunday => first.weekday().num_days_from_sunday(),
    };
    let start = first - Duration::days(i64::from(leading));
    (0..42_i64)
        .map(|offset| {
            let date = start + Duration::days(offset);
            let in_month = date.year() == year && date.month() == clamped_month;
            CalendarDayCell { date, in_month }
        })
        .collect()
}

/// Builds time slot options across 24 hours with optional relative duration hints formatted via `catalog`.
#[must_use]
pub fn build_time_slots_in(
    catalog: &Catalog,
    step_minutes: u16,
    use_24h: bool,
    reference_start: Option<NaiveTime>,
) -> Vec<TimeSlotOption> {
    let step = u32::from(step_minutes.clamp(1, 60));
    let base_minutes = reference_start.map_or(0, |t| t.hour() * 60 + t.minute());
    let mut slots = Vec::with_capacity((1440 / step as usize) + 1);
    let mut offset = 0_u32;
    while offset < 1440 {
        let total = (base_minutes + offset) % 1440;
        let hour = total / 60;
        let minute = total % 60;
        if let Some(time) = NaiveTime::from_hms_opt(hour, minute, 0) {
            let duration_hint =
                reference_start.map(|_| format_relative_duration_in(catalog, offset));
            slots.push(TimeSlotOption {
                time,
                label: format_time_display(time, use_24h),
                duration_hint,
            });
        }
        offset += step;
    }
    slots
}

/// Builds time slot options across 24 hours in the active GDS locale with optional relative duration hints.
#[must_use]
pub fn build_time_slots(
    step_minutes: u16,
    use_24h: bool,
    reference_start: Option<NaiveTime>,
) -> Vec<TimeSlotOption> {
    with_active_catalog(|catalog| {
        build_time_slots_in(catalog, step_minutes, use_24h, reference_start)
    })
}

/// Finds the exact matching slot index, or the slot closest in linear minutes to `target`.
#[must_use]
pub(super) fn nearest_time_slot_index(slots: &[TimeSlotOption], target: NaiveTime) -> usize {
    if slots.is_empty() {
        return 0;
    }
    if let Some(exact) = slots.iter().position(|s| s.time == target) {
        return exact;
    }
    let target_mins = i32::try_from(target.hour() * 60 + target.minute()).unwrap_or(0);
    slots
        .iter()
        .enumerate()
        .min_by_key(|(_, slot)| {
            let mins = i32::try_from(slot.time.hour() * 60 + slot.time.minute()).unwrap_or(0);
            (mins - target_mins).abs()
        })
        .map_or(0, |(idx, _)| idx)
}
