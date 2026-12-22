//! Pure calendar/time parsing, localization formatting, grid layout, and slot generation
//! shared by [`super::DatePickerField`] and [`super::TimePickerField`].

use chrono::{Datelike, Duration, NaiveDate, NaiveTime, Timelike, Weekday};

use crate::app::Gds;
use crate::i18n::Language;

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

/// Returns `true` when the active GDS UI locale is Chinese (`zh-CN`).
#[must_use]
pub(super) fn is_zh() -> bool {
    Gds::try_current().is_some_and(|g| g.i18n().language_untracked() == Language::Chinese)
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

fn parse_english_month(token: &str) -> Option<u32> {
    match token.to_ascii_lowercase().as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        _ => None,
    }
}

fn is_english_weekday(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "mon"
            | "monday"
            | "tue"
            | "tuesday"
            | "wed"
            | "wednesday"
            | "thu"
            | "thursday"
            | "fri"
            | "friday"
            | "sat"
            | "saturday"
            | "sun"
            | "sunday"
    )
}

fn parse_ascii_digits(token: &str, min_len: usize, max_len: usize) -> Option<u32> {
    if !(min_len..=max_len).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    token.parse::<u32>().ok()
}

fn parse_english_month_date(trimmed: &str, reference: NaiveDate) -> Option<NaiveDate> {
    let tokens: Vec<&str> = trimmed
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
        .filter(|s| !s.is_empty())
        .collect();
    let tokens = match tokens.as_slice() {
        [first, rest @ ..] if is_english_weekday(first) => rest,
        slice => slice,
    };
    match tokens {
        [first, second, y_tok] => {
            let (month, day) = if let Some(m) = parse_english_month(first) {
                (m, parse_ascii_digits(second, 1, 2)?)
            } else {
                (
                    parse_english_month(second)?,
                    parse_ascii_digits(first, 1, 2)?,
                )
            };
            let year = i32::try_from(parse_ascii_digits(y_tok, 4, 4)?).ok()?;
            NaiveDate::from_ymd_opt(year, month, day)
        }
        [m_tok, d_tok] => {
            let month = parse_english_month(m_tok)?;
            let day = parse_ascii_digits(d_tok, 1, 2)?;
            NaiveDate::from_ymd_opt(reference.year(), month, day)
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
        let year = cleaned.get(0..4)?.parse::<i32>().ok()?;
        let month = cleaned.get(4..6)?.parse::<u32>().ok()?;
        let day = cleaned.get(6..8)?.parse::<u32>().ok()?;
        return NaiveDate::from_ymd_opt(year, month, day);
    }

    let unified = cleaned.replace(['/', '.'], "-");
    let parts: Vec<&str> = unified.split('-').map(str::trim).collect();
    match parts.as_slice() {
        [y_str, m_str, d_str]
            if y_str.len() == 4
                && !m_str.is_empty()
                && !d_str.is_empty()
                && y_str.bytes().all(|b| b.is_ascii_digit())
                && m_str.bytes().all(|b| b.is_ascii_digit())
                && d_str.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let year = y_str.parse::<i32>().ok()?;
            let month = m_str.parse::<u32>().ok()?;
            let day = d_str.parse::<u32>().ok()?;
            NaiveDate::from_ymd_opt(year, month, day)
        }
        [m_str, d_str]
            if !m_str.is_empty()
                && !d_str.is_empty()
                && m_str.bytes().all(|b| b.is_ascii_digit())
                && d_str.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let month = m_str.parse::<u32>().ok()?;
            let day = d_str.parse::<u32>().ok()?;
            NaiveDate::from_ymd_opt(reference.year(), month, day)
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
        (rest.trim(), Some(false))
    } else if let Some(rest) = trimmed.strip_suffix("pm") {
        (rest.trim(), Some(true))
    } else if let Some(rest) = trimmed.strip_suffix('a') {
        (rest.trim(), Some(false))
    } else if let Some(rest) = trimmed.strip_suffix('p') {
        (rest.trim(), Some(true))
    } else {
        (trimmed, None)
    };

    if body.is_empty() {
        return None;
    }

    let (mut hour, minute) = if let Some((h_str, m_str)) = body.split_once(':') {
        let h_str = h_str.trim();
        let m_str = m_str.trim();
        if h_str.is_empty()
            || m_str.is_empty()
            || h_str.len() > 2
            || m_str.len() > 2
            || !h_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        (h_str.parse::<u32>().ok()?, m_str.parse::<u32>().ok()?)
    } else if body.bytes().all(|b| b.is_ascii_digit()) {
        match body.len() {
            1 | 2 => (body.parse::<u32>().ok()?, 0),
            3 => (
                body.get(0..1)?.parse::<u32>().ok()?,
                body.get(1..3)?.parse::<u32>().ok()?,
            ),
            4 => (
                body.get(0..2)?.parse::<u32>().ok()?,
                body.get(2..4)?.parse::<u32>().ok()?,
            ),
            _ => return None,
        }
    } else {
        return None;
    };

    if let Some(is_pm) = meridiem {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = match (hour, is_pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, false) => h,
            (h, true) => h + 12,
        };
    }

    if hour >= 24 || minute >= 60 {
        return None;
    }
    NaiveTime::from_hms_opt(hour, minute, 0)
}

fn weekday_label_en(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    }
}

fn weekday_label_zh(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "周一",
        Weekday::Tue => "周二",
        Weekday::Wed => "周三",
        Weekday::Thu => "周四",
        Weekday::Fri => "周五",
        Weekday::Sat => "周六",
        Weekday::Sun => "周日",
    }
}

fn month_full_en(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

/// Full localized month label (`"1月"`..`"12月"` in Chinese, `"January"`..`"December"` in English).
#[must_use]
pub fn month_full_label(month: u32, zh: bool) -> &'static str {
    if zh {
        month_short_label(month, true)
    } else {
        month_full_en(month)
    }
}

/// Short localized month label (`"1月"`..`"12月"` in Chinese, `"Jan"`..`"Dec"` in English).
#[must_use]
pub fn month_short_label(month: u32, zh: bool) -> &'static str {
    if zh {
        match month {
            1 => "1月",
            2 => "2月",
            3 => "3月",
            4 => "4月",
            5 => "5月",
            6 => "6月",
            7 => "7月",
            8 => "8月",
            9 => "9月",
            10 => "10月",
            11 => "11月",
            12 => "12月",
            _ => "",
        }
    } else {
        match month {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "",
        }
    }
}

/// Formats a date for trigger display (`"2027年1月8日 周五"` or `"Fri, Jan 8, 2027"`).
#[must_use]
pub fn format_date_display(date: NaiveDate, zh: bool) -> String {
    if zh {
        format!(
            "{}年{}月{}日 {}",
            date.year(),
            date.month(),
            date.day(),
            weekday_label_zh(date.weekday())
        )
    } else {
        format!(
            "{}, {} {}, {}",
            weekday_label_en(date.weekday()),
            month_short_label(date.month(), false),
            date.day(),
            date.year()
        )
    }
}

/// Formats a month-year heading (`"2027年1月"` or `"January 2027"`).
#[must_use]
pub fn format_month_year(year: i32, month: u32, zh: bool) -> String {
    if zh {
        format!("{year}年{month}月")
    } else {
        format!("{} {year}", month_full_en(month))
    }
}

/// Formats a single year cell or heading (`"2027年"` or `"2027"`).
#[must_use]
pub fn format_year_label(year: i32, zh: bool) -> String {
    if zh {
        format!("{year}年")
    } else {
        year.to_string()
    }
}

/// Returns the 7 column header abbreviations ordered according to `week_start`.
#[must_use]
pub fn weekday_short_initials(week_start: WeekStartDay, zh: bool) -> [&'static str; 7] {
    match (week_start, zh) {
        (WeekStartDay::Monday, true) => ["一", "二", "三", "四", "五", "六", "日"],
        (WeekStartDay::Sunday, true) => ["日", "一", "二", "三", "四", "五", "六"],
        (WeekStartDay::Monday, false) => ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"],
        (WeekStartDay::Sunday, false) => ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"],
    }
}

/// Formats a time in 24-hour (`"06:40"`) or 12-hour (`"6:40 AM"`, `"2:30 PM"`) form.
#[must_use]
pub fn format_time_display(time: NaiveTime, use_24h: bool) -> String {
    if use_24h {
        format!("{:02}:{:02}", time.hour(), time.minute())
    } else {
        let hour = time.hour();
        let (hour_12, suffix) = match hour {
            0 => (12, "AM"),
            1..=11 => (hour, "AM"),
            12 => (12, "PM"),
            _ => (hour - 12, "PM"),
        };
        format!("{hour_12}:{:02} {suffix}", time.minute())
    }
}

/// Formats a relative duration offset in minutes (`"30 min"` / `"30 分钟"`, `"1 hr"` / `"1 小时"`,
/// `"1.5 hrs"` / `"1.5 小时"`, `"1h 15m"` / `"1 小时 15 分"`).
#[must_use]
pub fn format_relative_duration(minutes: u32, zh: bool) -> String {
    if minutes < 60 {
        return if zh {
            format!("{minutes} 分钟")
        } else {
            format!("{minutes} min")
        };
    }
    let hours = minutes / 60;
    let rem = minutes % 60;
    if rem == 0 {
        if zh {
            format!("{hours} 小时")
        } else if hours == 1 {
            "1 hr".to_owned()
        } else {
            format!("{hours} hrs")
        }
    } else if rem == 30 {
        if zh {
            format!("{hours}.5 小时")
        } else {
            format!("{hours}.5 hrs")
        }
    } else if zh {
        format!("{hours} 小时 {rem} 分")
    } else {
        format!("{hours}h {rem}m")
    }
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

/// Builds time slot options across 24 hours with optional relative duration hints from `reference_start`.
#[must_use]
pub fn build_time_slots(
    step_minutes: u16,
    use_24h: bool,
    reference_start: Option<NaiveTime>,
    zh: bool,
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
            let duration_hint = reference_start.map(|_| format_relative_duration(offset, zh));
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
