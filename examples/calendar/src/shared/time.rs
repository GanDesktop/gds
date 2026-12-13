//! Locale-aware date, time, duration, and timezone formatting helpers (`tabular-nums` ready).
//!
//! Strictly free of `entities` imports (FSD bottom layer).

use chrono::{
    DateTime, Datelike as _, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike as _, Utc,
    Weekday,
};
use chrono_tz::Tz;
use gds::{app::Gds, i18n::Language};

pub fn is_zh() -> bool {
    Gds::try_current().is_some_and(|gds| gds.i18n().language_untracked() == Language::Chinese)
}

/// Supported primary/secondary timezone choices presented in editors and Settings.
pub const COMMON_TIMEZONES: &[(&str, &str)] = &[
    ("Asia/Shanghai", "Asia/Shanghai (UTC+8)"),
    ("UTC", "UTC"),
    ("America/New_York", "America/New_York"),
    ("America/Los_Angeles", "America/Los_Angeles"),
    ("Europe/Berlin", "Europe/Berlin"),
    ("Europe/London", "Europe/London"),
    ("Asia/Tokyo", "Asia/Tokyo (UTC+9)"),
];

pub fn parse_tz(name: &str) -> Tz {
    name.parse::<Tz>().unwrap_or(Tz::Asia__Shanghai)
}

pub fn short_tz_label(zone: Tz) -> String {
    let name = zone.name();
    match name {
        "UTC" | "Etc/UTC" => "UTC".to_owned(),
        _ => name.rsplit('/').next().unwrap_or(name).replace('_', " "),
    }
}

pub fn format_time(time: NaiveTime, use_24h: bool) -> String {
    if use_24h {
        format!("{:02}:{:02}", time.hour(), time.minute())
    } else {
        let (is_pm, hour12) = time.hour12();
        let suffix = if is_pm { "PM" } else { "AM" };
        format!("{hour12}:{:02} {suffix}", time.minute())
    }
}

pub fn format_hour(hour: u32, use_24h: bool) -> String {
    if use_24h {
        format!("{hour:02}:00")
    } else if hour == 0 {
        "12 AM".to_owned()
    } else if hour < 12 {
        format!("{hour} AM")
    } else if hour == 12 {
        "12 PM".to_owned()
    } else {
        format!("{} PM", hour - 12)
    }
}

/// Converts `date @ primary_hour:00` in `primary` timezone into a compact `tabular-nums` label
/// in `secondary` timezone (handling DST transitions accurately on `date`).
pub fn format_secondary_hour(
    date: NaiveDate,
    primary_hour: u32,
    primary: Tz,
    secondary: Tz,
    use_24h: bool,
) -> String {
    use chrono::TimeZone as _;
    let local = NaiveDateTime::new(
        date,
        NaiveTime::from_hms_opt(primary_hour.min(23), 0, 0).unwrap_or(NaiveTime::MIN),
    );
    let primary_dt = primary
        .from_local_datetime(&local)
        .earliest()
        .or_else(|| primary.from_local_datetime(&local).latest())
        .unwrap_or_else(|| local.and_utc().with_timezone(&primary));
    let sec_local = primary_dt.with_timezone(&secondary).naive_local();
    if sec_local.minute() == 0 {
        format_hour(sec_local.hour(), use_24h)
    } else {
        format_time(sec_local.time(), use_24h)
    }
}

pub fn format_minutes_of_day(minute: u16, use_24h: bool) -> String {
    let clamped = minute.min(24 * 60);
    if clamped == 24 * 60 {
        return if use_24h {
            "24:00".to_owned()
        } else {
            "12:00 AM".to_owned()
        };
    }
    let time = NaiveTime::from_hms_opt(u32::from(clamped / 60), u32::from(clamped % 60), 0)
        .unwrap_or(NaiveTime::MIN);
    format_time(time, use_24h)
}

pub fn weekday_short_of(date: NaiveDate) -> &'static str {
    if is_zh() {
        return match date.weekday() {
            Weekday::Mon => "周一",
            Weekday::Tue => "周二",
            Weekday::Wed => "周三",
            Weekday::Thu => "周四",
            Weekday::Fri => "周五",
            Weekday::Sat => "周六",
            Weekday::Sun => "周日",
        };
    }
    match date.weekday() {
        Weekday::Mon => "MON",
        Weekday::Tue => "TUE",
        Weekday::Wed => "WED",
        Weekday::Thu => "THU",
        Weekday::Fri => "FRI",
        Weekday::Sat => "SAT",
        Weekday::Sun => "SUN",
    }
}

pub fn month_short_of(date: NaiveDate) -> &'static str {
    if is_zh() {
        return match date.month() {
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
            _ => "12月",
        };
    }
    match date.month() {
        1 => "JAN",
        2 => "FEB",
        3 => "MAR",
        4 => "APR",
        5 => "MAY",
        6 => "JUN",
        7 => "JUL",
        8 => "AUG",
        9 => "SEP",
        10 => "OCT",
        11 => "NOV",
        _ => "DEC",
    }
}

pub fn month_name(month: u32) -> &'static str {
    if is_zh() {
        return match month {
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
            _ => "12月",
        };
    }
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
        _ => "December",
    }
}

pub fn format_month_day(date: NaiveDate) -> String {
    if is_zh() {
        format!("{}月{}日", date.month(), date.day())
    } else {
        date.format("%b %-d").to_string()
    }
}

pub fn format_date_full(date: NaiveDate) -> String {
    if is_zh() {
        format!(
            "{}年{}月{}日 {}",
            date.year(),
            date.month(),
            date.day(),
            weekday_short_of(date)
        )
    } else {
        date.format("%a, %b %-d, %Y").to_string()
    }
}

pub fn format_date_long(date: NaiveDate) -> String {
    if is_zh() {
        format!("{}年{}月{}日", date.year(), date.month(), date.day())
    } else {
        date.format("%b %-d, %Y").to_string()
    }
}

pub fn format_date_weekday_md(date: NaiveDate) -> String {
    if is_zh() {
        format!(
            "{}月{}日 {}",
            date.month(),
            date.day(),
            weekday_short_of(date)
        )
    } else {
        date.format("%A, %b %-d").to_string()
    }
}

pub fn format_duration_minutes(total_minutes: i64) -> String {
    let mins = total_minutes.max(0);
    let hours = mins / 60;
    let rem = mins % 60;
    if is_zh() {
        match (hours, rem) {
            (0, m) => format!("{m} 分钟"),
            (h, 0) => format!("{h} 小时"),
            (h, m) => format!("{h} 小时 {m} 分钟"),
        }
    } else {
        match (hours, rem) {
            (0, m) => format!("{m}m"),
            (h, 0) => format!("{h}h"),
            (h, m) => format!("{h}h {m}m"),
        }
    }
}

pub fn format_all_day_summary(start: NaiveDate, end_exclusive: NaiveDate) -> String {
    let last = end_exclusive.pred_opt().unwrap_or(start);
    if is_zh() {
        if last <= start {
            format!("{} · 全天", format_date_full(start))
        } else {
            format!(
                "{} – {} · 全天",
                format_month_day(start),
                format_date_long(last)
            )
        }
    } else if last <= start {
        format!("{} · All day", start.format("%a, %b %-d, %Y"))
    } else {
        format!(
            "{} – {} · All day",
            start.format("%b %-d"),
            last.format("%b %-d, %Y")
        )
    }
}

pub fn format_timed_summary(start: NaiveDateTime, end: NaiveDateTime, use_24h: bool) -> String {
    let start_t = format_time(start.time(), use_24h);
    let end_t = format_time(end.time(), use_24h);
    if start.date() == end.date() {
        format!("{} · {start_t} – {end_t}", format_date_full(start.date()))
    } else {
        format!(
            "{} {start_t} – {} {end_t}",
            format_month_day(start.date()),
            format_date_long(end.date())
        )
    }
}

pub fn format_secondary_tz_range(
    start: DateTime<Tz>,
    end: DateTime<Tz>,
    secondary: Tz,
    use_24h: bool,
) -> String {
    let s = start.with_timezone(&secondary).naive_local();
    let e = end.with_timezone(&secondary).naive_local();
    let label = short_tz_label(secondary);
    let s_t = format_time(s.time(), use_24h);
    let e_t = format_time(e.time(), use_24h);
    if s.date() == start.date_naive() {
        format!("{s_t} – {e_t} {label}")
    } else {
        format!("{} {s_t} – {e_t} {label}", format_month_day(s.date()))
    }
}

pub fn format_countdown(fire_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let delta = fire_at - now;
    let mins = delta.num_minutes();
    if is_zh() {
        if mins <= 0 {
            "现在".to_owned()
        } else if mins < 60 {
            format!("{mins} 分钟后")
        } else if mins < 24 * 60 {
            let h = mins / 60;
            let m = mins % 60;
            if m == 0 {
                format!("{h} 小时后")
            } else {
                format!("{h} 小时 {m} 分钟后")
            }
        } else {
            let d = mins / (24 * 60);
            format!("{d} 天后")
        }
    } else if mins <= 0 {
        "Now".to_owned()
    } else if mins < 60 {
        format!("in {mins}m")
    } else if mins < 24 * 60 {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 {
            format!("in {h}h")
        } else {
            format!("in {h}h {m}m")
        }
    } else {
        let d = mins / (24 * 60);
        format!("in {d}d")
    }
}

pub fn format_reminder_minutes(mins: i64) -> String {
    if is_zh() {
        if mins >= 1440 && mins % 1440 == 0 {
            format!("开始前 {} 天", mins / 1440)
        } else if mins >= 60 && mins % 60 == 0 {
            format!("开始前 {} 小时", mins / 60)
        } else {
            format!("开始前 {mins} 分钟")
        }
    } else if mins >= 1440 && mins % 1440 == 0 {
        let days = mins / 1440;
        if days == 1 {
            "1 day before start".to_owned()
        } else {
            format!("{days} days before start")
        }
    } else if mins >= 60 && mins % 60 == 0 {
        let hours = mins / 60;
        if hours == 1 {
            "1 hour before start".to_owned()
        } else {
            format!("{hours} hours before start")
        }
    } else {
        format!("{mins} min before start")
    }
}

pub fn format_event_count(count: usize) -> String {
    if is_zh() {
        format!("{count} 个日程")
    } else if count == 1 {
        "1 event".to_owned()
    } else {
        format!("{count} events")
    }
}

pub fn month_heading(date: NaiveDate) -> String {
    if is_zh() {
        format!("{}年{}月", date.year(), date.month())
    } else {
        date.format("%B %Y").to_string()
    }
}

pub fn year_heading(date: NaiveDate) -> String {
    if is_zh() {
        format!("{}年", date.year())
    } else {
        format!("{}", date.year())
    }
}

pub fn week_heading(start: NaiveDate) -> String {
    let end = start + Duration::days(6);
    if is_zh() {
        if start.month() == end.month() {
            format!(
                "{}年{}月{}日 – {}日",
                start.year(),
                start.month(),
                start.day(),
                end.day()
            )
        } else {
            format!(
                "{}年{}月{}日 – {}月{}日",
                start.year(),
                start.month(),
                start.day(),
                end.month(),
                end.day()
            )
        }
    } else if start.year() != end.year() {
        format!(
            "{} – {}",
            start.format("%b %-d, %Y"),
            end.format("%b %-d, %Y")
        )
    } else if start.month() != end.month() {
        format!(
            "{} – {}, {}",
            start.format("%b %-d"),
            end.format("%b %-d"),
            end.year()
        )
    } else {
        format!("{} – {}, {}", start.format("%b %-d"), end.day(), end.year())
    }
}

pub fn day_heading(date: NaiveDate) -> String {
    if is_zh() {
        format_date_full(date)
    } else {
        date.format("%A, %b %-d, %Y").to_string()
    }
}

pub fn weekday_short_headers(sunday_first: bool) -> [&'static str; 7] {
    if is_zh() {
        return if sunday_first {
            ["周日", "周一", "周二", "周三", "周四", "周五", "周六"]
        } else {
            ["周一", "周二", "周三", "周四", "周五", "周六", "周日"]
        };
    }
    if sunday_first {
        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
    } else {
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    }
}

pub fn weekday_initials(sunday_first: bool) -> [&'static str; 7] {
    if is_zh() {
        return if sunday_first {
            ["日", "一", "二", "三", "四", "五", "六"]
        } else {
            ["一", "二", "三", "四", "五", "六", "日"]
        };
    }
    if sunday_first {
        ["S", "M", "T", "W", "T", "F", "S"]
    } else {
        ["M", "T", "W", "T", "F", "S", "S"]
    }
}

pub fn shift_months(date: NaiveDate, delta: i32) -> NaiveDate {
    let total = date.year() * 12 + (date.month0() as i32) + delta;
    let year = total.div_euclid(12);
    let month = (total.rem_euclid(12) + 1) as u32;
    let max_day = days_in_month(year, month);
    let day = date.day().min(max_day);
    NaiveDate::from_ymd_opt(year, month, day).unwrap_or(date)
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|d| d.pred_opt())
        .map_or(28, |d| d.day())
}

pub fn parse_date_input(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()
}

pub fn parse_time_input(raw: &str) -> Option<NaiveTime> {
    let clean = raw.trim();
    NaiveTime::parse_from_str(clean, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(clean, "%H:%M:%S"))
        .ok()
}

pub fn format_date_input(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

pub fn format_time_input(time: NaiveTime) -> String {
    format!("{:02}:{:02}", time.hour(), time.minute())
}
