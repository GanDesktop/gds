//! Natural-language Quick-Add parser supporting English and Simplified Chinese inputs.
//!
//! Examples:
//! - `"Wayland Compositor Sync tomorrow 14:00-15:30 @Matrix #wayland !15m"`
//! - `"2026-12-18 09:30 Release Triage 45m #work"`
//! - `"明天 10:00-11:30 日历设计评审 @会议室A #work !10m"`
//! - `"Team Retreat Fri all-day #personal"`
use super::model::{AlarmTrigger, CalendarCollection, CalendarId, EventDraft, EventTiming};
use chrono::{Datelike, Days, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday};
use chrono_tz::Tz;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuickAddError {
    #[error("enter an event title to quick-add")]
    EmptyInput,
    #[error("add a title for this event")]
    EmptyTitle,
}

/// Evaluation context for relative dates (`today`, `明天`, `Fri`), calendar matching, and defaults.
#[derive(Debug, Clone)]
pub struct QuickAddContext<'a> {
    pub now: NaiveDateTime,
    pub zone: Tz,
    pub calendars: &'a [CalendarCollection],
    pub default_calendar: CalendarId,
    pub default_duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuickAddTokenKind {
    Title,
    Date,
    Time,
    Duration,
    AllDay,
    Calendar,
    Category,
    Location,
    Reminder,
}

/// One classified token in the input string, carrying its UTF-8 byte span for live highlight chips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickAddToken {
    pub kind: QuickAddTokenKind,
    pub text: String,
    pub range: Range<usize>,
}

/// Parsed live preview ready for UI chips and conversion into an [`EventDraft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickAddPreview {
    pub title: String,
    pub timing: EventTiming,
    pub calendar_id: CalendarId,
    pub location: Option<String>,
    pub categories: Vec<String>,
    pub reminder: Option<AlarmTrigger>,
    pub tokens: Vec<QuickAddToken>,
}

impl QuickAddPreview {
    /// Parses `input` into a structured preview with classified tokens.
    ///
    /// # Errors
    ///
    /// Fails when `input` is blank or contains only metadata tokens without a title.
    pub fn parse(input: &str, ctx: &QuickAddContext<'_>) -> Result<Self, QuickAddError> {
        if input.trim().is_empty() {
            return Err(QuickAddError::EmptyInput);
        }
        let raw_tokens = tokenize(input);
        let today = ctx.now.date();

        let mut title_parts: Vec<&str> = Vec::new();
        let mut tokens: Vec<QuickAddToken> = Vec::with_capacity(raw_tokens.len());
        let mut date: Option<NaiveDate> = None;
        let mut time_range: Option<(NaiveTime, Option<NaiveTime>)> = None;
        let mut duration: Option<Duration> = None;
        let mut all_day = false;
        let mut calendar_id = ctx.default_calendar.clone();
        let mut location: Option<String> = None;
        let mut categories: Vec<String> = Vec::new();
        let mut reminder: Option<AlarmTrigger> = None;

        let mut i = 0usize;
        while i < raw_tokens.len() {
            let tok = &raw_tokens[i];
            let text = tok.text;

            // Two-word English relative weekday: "next mon" / "next friday".
            if date.is_none()
                && text.eq_ignore_ascii_case("next")
                && let Some(next_tok) = raw_tokens.get(i + 1)
                && let Some(wd) = parse_english_weekday(next_tok.text)
            {
                let resolved = next_weekday(today, wd, true);
                date = Some(resolved);
                let combined_range = tok.range.start..next_tok.range.end;
                tokens.push(QuickAddToken {
                    kind: QuickAddTokenKind::Date,
                    text: input[combined_range.clone()].to_owned(),
                    range: combined_range,
                });
                i += 2;
                continue;
            }

            // Location: @Room / @"Meeting Room A"
            if let Some(loc_raw) = text.strip_prefix('@')
                && !loc_raw.is_empty()
            {
                let loc = loc_raw.trim_matches('"');
                if !loc.is_empty() {
                    location = Some(loc.to_owned());
                    tokens.push(QuickAddToken {
                        kind: QuickAddTokenKind::Location,
                        text: loc.to_owned(),
                        range: tok.range.clone(),
                    });
                    i += 1;
                    continue;
                }
            }

            // Calendar or Category: #work / #wayland / #sprint
            if let Some(tag) = text.strip_prefix('#')
                && !tag.is_empty()
            {
                if let Some(matched) = match_calendar(tag, ctx.calendars) {
                    calendar_id = matched;
                    tokens.push(QuickAddToken {
                        kind: QuickAddTokenKind::Calendar,
                        text: tag.to_owned(),
                        range: tok.range.clone(),
                    });
                } else {
                    if !categories.iter().any(|c| c.eq_ignore_ascii_case(tag)) {
                        categories.push(tag.to_owned());
                    }
                    tokens.push(QuickAddToken {
                        kind: QuickAddTokenKind::Category,
                        text: tag.to_owned(),
                        range: tok.range.clone(),
                    });
                }
                i += 1;
                continue;
            }

            // Reminder: !15m / !1h / !1d / !10分
            if let Some(rem_raw) = text.strip_prefix('!')
                && let Some(minutes) = parse_duration_minutes(rem_raw, true)
            {
                reminder = Some(AlarmTrigger::before_start(minutes));
                tokens.push(QuickAddToken {
                    kind: QuickAddTokenKind::Reminder,
                    text: text.to_owned(),
                    range: tok.range.clone(),
                });
                i += 1;
                continue;
            }

            // All-day keyword
            if is_all_day_keyword(text) {
                all_day = true;
                tokens.push(QuickAddToken {
                    kind: QuickAddTokenKind::AllDay,
                    text: text.to_owned(),
                    range: tok.range.clone(),
                });
                i += 1;
                continue;
            }

            // Explicit or relative date
            if date.is_none()
                && let Some(parsed_date) = parse_date_token(text, today)
            {
                date = Some(parsed_date);
                tokens.push(QuickAddToken {
                    kind: QuickAddTokenKind::Date,
                    text: text.to_owned(),
                    range: tok.range.clone(),
                });
                i += 1;
                continue;
            }

            // Time or time range
            if time_range.is_none()
                && let Some(parsed_time) = parse_time_token(text)
            {
                time_range = Some(parsed_time);
                tokens.push(QuickAddToken {
                    kind: QuickAddTokenKind::Time,
                    text: text.to_owned(),
                    range: tok.range.clone(),
                });
                i += 1;
                continue;
            }

            // Duration: 45m / 1h30m / 2小时
            if duration.is_none()
                && let Some(minutes) = parse_duration_minutes(text, false)
                && minutes > 0
            {
                duration = Some(Duration::minutes(minutes));
                tokens.push(QuickAddToken {
                    kind: QuickAddTokenKind::Duration,
                    text: text.to_owned(),
                    range: tok.range.clone(),
                });
                i += 1;
                continue;
            }

            title_parts.push(text);
            tokens.push(QuickAddToken {
                kind: QuickAddTokenKind::Title,
                text: text.to_owned(),
                range: tok.range.clone(),
            });
            i += 1;
        }

        let title = title_parts.join(" ").trim().to_owned();
        if title.is_empty() {
            return Err(QuickAddError::EmptyTitle);
        }

        let target_date = date.unwrap_or(today);
        let default_dur = if ctx.default_duration > Duration::zero() {
            ctx.default_duration
        } else {
            Duration::hours(1)
        };

        let timing = if all_day {
            let end_exclusive = target_date.succ_opt().unwrap_or(target_date);
            EventTiming::AllDay {
                start: target_date,
                end_exclusive,
            }
        } else {
            let (start_dt, end_dt) = match time_range {
                Some((start_t, Some(end_t))) => {
                    let start_dt = target_date.and_time(start_t);
                    let end_date = if end_t <= start_t {
                        target_date.succ_opt().unwrap_or(target_date)
                    } else {
                        target_date
                    };
                    (start_dt, end_date.and_time(end_t))
                }
                Some((start_t, None)) => {
                    let start_dt = target_date.and_time(start_t);
                    let dur = duration.unwrap_or(default_dur);
                    (start_dt, start_dt + dur)
                }
                None => {
                    let start_t = if target_date == today {
                        next_whole_hour(ctx.now.time())
                    } else {
                        NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN)
                    };
                    let start_dt = target_date.and_time(start_t);
                    let dur = duration.unwrap_or(default_dur);
                    (start_dt, start_dt + dur)
                }
            };
            EventTiming::zoned(ctx.zone, start_dt, end_dt)
        };

        Ok(Self {
            title,
            timing,
            calendar_id,
            location,
            categories,
            reminder,
            tokens,
        })
    }

    #[must_use]
    pub fn into_draft(self) -> EventDraft {
        let mut draft = EventDraft::new(self.calendar_id, self.timing);
        draft.summary = self.title;
        draft.location = self.location.unwrap_or_default();
        draft.categories = self.categories;
        if let Some(alarm) = self.reminder {
            draft.alarms.push(alarm);
        }
        draft
    }
}

struct RawToken<'a> {
    text: &'a str,
    range: Range<usize>,
}

/// Splits on Unicode whitespace while keeping `@"Quoted Location"` intact as one token.
fn tokenize(input: &str) -> Vec<RawToken<'_>> {
    let mut out = Vec::new();
    let mut iter = input.char_indices().peekable();
    while let Some(&(start, ch)) = iter.peek() {
        if ch.is_whitespace() {
            iter.next();
            continue;
        }
        let mut end = start;
        let mut in_quotes = false;
        while let Some(&(idx, c)) = iter.peek() {
            if c == '"' {
                in_quotes = !in_quotes;
                end = idx + c.len_utf8();
                iter.next();
            } else if c.is_whitespace() && !in_quotes {
                break;
            } else {
                end = idx + c.len_utf8();
                iter.next();
            }
        }
        out.push(RawToken {
            text: &input[start..end],
            range: start..end,
        });
    }
    out
}

fn match_calendar(tag: &str, calendars: &[CalendarCollection]) -> Option<CalendarId> {
    let needle = tag.to_lowercase();
    // 1. Exact slug or display name match.
    if let Some(col) = calendars.iter().find(|c| {
        c.id.as_str().eq_ignore_ascii_case(tag) || c.display_name.eq_ignore_ascii_case(tag)
    }) {
        return Some(col.id.clone());
    }
    // 2. Unambiguous slug prefix or first word of display name (e.g., #wayland -> wayland-oss).
    let mut matches = calendars.iter().filter(|c| {
        c.id.as_str().starts_with(&needle)
            || c.display_name
                .split_whitespace()
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(tag))
    });
    let first = matches.next()?;
    if matches.next().is_none() {
        Some(first.id.clone())
    } else {
        None
    }
}

fn is_all_day_keyword(token: &str) -> bool {
    token.eq_ignore_ascii_case("all-day")
        || token.eq_ignore_ascii_case("allday")
        || token == "全天"
        || token == "整天"
}

fn parse_date_token(token: &str, today: NaiveDate) -> Option<NaiveDate> {
    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "today" => return Some(today),
        "tomorrow" | "tmr" => return today.succ_opt(),
        "yesterday" => return today.pred_opt(),
        _ => {}
    }
    match token {
        "今天" | "今日" => return Some(today),
        "明天" | "明日" => return today.succ_opt(),
        "后天" => return today.checked_add_days(Days::new(2)),
        "昨天" | "昨日" => return today.pred_opt(),
        _ => {}
    }
    if let Some(wd) = parse_english_weekday(&lower) {
        return Some(next_weekday(today, wd, false));
    }
    if let Some(rest) = token.strip_prefix("下")
        && let Some(wd) = parse_chinese_weekday(rest)
    {
        return Some(next_weekday(today, wd, true));
    }
    if let Some(wd) = parse_chinese_weekday(token) {
        return Some(next_weekday(today, wd, false));
    }
    // ISO YYYY-MM-DD or YYYY/MM/DD
    if let Ok(d) = NaiveDate::parse_from_str(token, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(token, "%Y/%m/%d"))
    {
        return Some(d);
    }
    // Chinese M月D日 / M月D号
    if let Some((m_part, d_part)) = token.split_once('月')
        && let Some(d_str) = d_part
            .strip_suffix('日')
            .or_else(|| d_part.strip_suffix('号'))
        && let (Ok(month), Ok(day)) = (m_part.parse::<u32>(), d_str.parse::<u32>())
    {
        return resolve_month_day(today, month, day);
    }
    // Short MM/DD (require '/' so decimals or version numbers are not confused with dates)
    if let Some((m_part, d_part)) = token.split_once('/')
        && !d_part.contains('/')
        && let (Ok(month), Ok(day)) = (m_part.parse::<u32>(), d_part.parse::<u32>())
    {
        return resolve_month_day(today, month, day);
    }
    None
}

fn resolve_month_day(today: NaiveDate, month: u32, day: u32) -> Option<NaiveDate> {
    let candidate = NaiveDate::from_ymd_opt(today.year(), month, day)?;
    if candidate < today {
        NaiveDate::from_ymd_opt(today.year() + 1, month, day).or(Some(candidate))
    } else {
        Some(candidate)
    }
}

fn parse_english_weekday(s: &str) -> Option<Weekday> {
    Some(match s.to_ascii_lowercase().as_str() {
        "mon" | "monday" => Weekday::Mon,
        "tue" | "tues" | "tuesday" => Weekday::Tue,
        "wed" | "wednesday" => Weekday::Wed,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thu,
        "fri" | "friday" => Weekday::Fri,
        "sat" | "saturday" => Weekday::Sat,
        "sun" | "sunday" => Weekday::Sun,
        _ => return None,
    })
}

fn parse_chinese_weekday(s: &str) -> Option<Weekday> {
    let suffix = s.strip_prefix("周").or_else(|| s.strip_prefix("星期"))?;
    Some(match suffix {
        "一" => Weekday::Mon,
        "二" => Weekday::Tue,
        "三" => Weekday::Wed,
        "四" => Weekday::Thu,
        "五" => Weekday::Fri,
        "六" => Weekday::Sat,
        "日" | "天" => Weekday::Sun,
        _ => return None,
    })
}

fn next_weekday(today: NaiveDate, target: Weekday, force_next_week: bool) -> NaiveDate {
    let cur = today.weekday().num_days_from_monday();
    let dst = target.num_days_from_monday();
    let delta = if force_next_week {
        (7 - cur) + dst
    } else if dst >= cur {
        dst - cur
    } else {
        7 - (cur - dst)
    };
    today
        .checked_add_days(Days::new(u64::from(delta)))
        .unwrap_or(today)
}

fn parse_time_token(token: &str) -> Option<(NaiveTime, Option<NaiveTime>)> {
    for sep in ['-', '–', '—', '~'] {
        if let Some((left, right)) = token.split_once(sep)
            && let (Some(start), Some(end)) = (parse_clock(left), parse_clock(right))
        {
            return Some((start, Some(end)));
        }
    }
    parse_clock(token).map(|start| (start, None))
}

fn parse_clock(raw: &str) -> Option<NaiveTime> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Chinese period prefix: 上午10点 / 下午2点半 / 晚上8:30
    let (zh_pm, zh_rest) =
        if let Some(r) = s.strip_prefix("上午").or_else(|| s.strip_prefix("早上")) {
            (Some(false), r)
        } else if let Some(r) = s
            .strip_prefix("下午")
            .or_else(|| s.strip_prefix("晚上"))
            .or_else(|| s.strip_prefix("傍晚"))
        {
            (Some(true), r)
        } else {
            (None, s)
        };
    if let Some((h_str, tail)) = zh_rest.split_once('点') {
        let mut h: u32 = h_str.parse().ok()?;
        let m: u32 = if tail.is_empty() || tail == "整" {
            0
        } else if tail == "半" {
            30
        } else {
            tail.trim_end_matches('分').parse().ok()?
        };
        if let Some(is_pm) = zh_pm {
            h = apply_meridiem(h, is_pm)?;
        }
        return NaiveTime::from_hms_opt(h, m, 0);
    }

    let lower = zh_rest.to_ascii_lowercase();
    let (meridiem, core) = if let Some(c) = lower.strip_suffix("am") {
        (Some(false), c)
    } else if let Some(c) = lower.strip_suffix("pm") {
        (Some(true), c)
    } else {
        (zh_pm, lower.as_str())
    };

    if let Some((h_str, m_str)) = core.split_once(':') {
        if m_str.len() != 2 || !m_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut h: u32 = h_str.parse().ok()?;
        let m: u32 = m_str.parse().ok()?;
        if let Some(is_pm) = meridiem {
            h = apply_meridiem(h, is_pm)?;
        }
        return NaiveTime::from_hms_opt(h, m, 0);
    }

    // Bare integer hour is accepted only when accompanied by am/pm or Chinese period prefix.
    if let Some(is_pm) = meridiem {
        let h: u32 = core.parse().ok()?;
        let h24 = apply_meridiem(h, is_pm)?;
        return NaiveTime::from_hms_opt(h24, 0, 0);
    }
    None
}

fn apply_meridiem(hour: u32, is_pm: bool) -> Option<u32> {
    if hour == 0 || hour > 12 {
        return None;
    }
    Some(match (hour, is_pm) {
        (12, false) => 0,
        (12, true) => 12,
        (h, true) => h + 12,
        (h, false) => h,
    })
}

/// Parses durations such as `45m`, `1h`, `1h30m`, `1d`, `30分钟`, `2小时`.
/// When `allow_zero` is true (`!0m` reminder at event start), `0m` succeeds.
fn parse_duration_minutes(raw: &str, allow_zero: bool) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Chinese durations: 15分 / 15分钟 / 2小时 / 1天
    for (suffix, mult) in [("分钟", 1i64), ("分", 1), ("小时", 60), ("天", 1440)] {
        if let Some(num) = s.strip_suffix(suffix)
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
        {
            let value: i64 = num.parse().ok()?;
            return (value > 0 || allow_zero).then_some(value.checked_mul(mult)?);
        }
    }

    let lower = s.to_ascii_lowercase();
    // Composite `1h30m`
    if let Some((h_part, m_part)) = lower.split_once('h')
        && let Some(m_num) = m_part.strip_suffix('m')
        && !h_part.is_empty()
        && !m_num.is_empty()
        && h_part.bytes().all(|b| b.is_ascii_digit())
        && m_num.bytes().all(|b| b.is_ascii_digit())
    {
        let hours: i64 = h_part.parse().ok()?;
        let mins: i64 = m_num.parse().ok()?;
        let total = hours.checked_mul(60)?.checked_add(mins)?;
        return (total > 0 || allow_zero).then_some(total);
    }

    for (suffix, mult) in [
        ("mins", 1i64),
        ("min", 1),
        ("m", 1),
        ("hrs", 60),
        ("hr", 60),
        ("h", 60),
        ("days", 1440),
        ("day", 1440),
        ("d", 1440),
    ] {
        if let Some(num) = lower.strip_suffix(suffix)
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
        {
            let value: i64 = num.parse().ok()?;
            return (value > 0 || allow_zero).then_some(value.checked_mul(mult)?);
        }
    }
    None
}

fn next_whole_hour(time: NaiveTime) -> NaiveTime {
    let next_hour = if time.minute() == 0 && time.second() == 0 {
        time.hour()
    } else {
        (time.hour() + 1).min(23)
    };
    NaiveTime::from_hms_opt(next_hour, 0, 0).unwrap_or(time)
}
