use super::{
    Issue, Parsed, Period, When, param, prop, value,
    zone::{Zones, datetime},
};
use chrono::{Days, Duration, NaiveDate, Utc};
use icalendar::parser::{Component, Property};

pub(super) fn moment(p: &Property<'_>, zones: &mut Zones<'_>) -> Parsed<When> {
    let s = p.val.as_str();
    let tz = param(p, "TZID");
    if param(p, "VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE")) {
        if tz.is_some() || s.len() != 8 {
            return Err(Issue::Invalid);
        }
        return Ok(When::Date(
            NaiveDate::parse_from_str(s, "%Y%m%d").map_err(|_| Issue::Invalid)?,
        ));
    }
    if param(p, "VALUE").is_some_and(|v| !v.eq_ignore_ascii_case("DATE-TIME")) {
        return Err(Issue::Invalid);
    }
    if let Some(s) = s.strip_suffix('Z') {
        if tz.is_some() {
            return Err(Issue::Invalid);
        }
        Ok(When::Zoned {
            source: "UTC".into(),
            time: datetime(s)?.and_utc().fixed_offset(),
        })
    } else {
        let wall = datetime(s)?;
        match tz {
            Some(id) => Ok(When::Zoned {
                source: id.to_owned(),
                time: zones.local(id, wall)?,
            }),
            None => Ok(When::Floating(wall)),
        }
    }
}

fn plus(start: &When, s: &str, zones: &mut Zones<'_>) -> Parsed<When> {
    let s = s.strip_prefix('+').unwrap_or(s);
    if !s.starts_with('P')
        || s.len() > 64
        || !s
            .bytes()
            .all(|c| c.is_ascii_digit() || b"PWDTHMS".contains(&c))
    {
        return Err(Issue::Invalid);
    }
    let span = s.parse::<jiff::Span>().map_err(|_| Issue::Invalid)?;
    if span.get_years() != 0
        || span.get_months() != 0
        || (span.get_weeks() != 0 && (s.contains('D') || s.contains('T')))
    {
        return Err(Issue::Invalid);
    }
    let days = Days::new(
        u64::try_from(i64::from(span.get_weeks()) * 7 + i64::from(span.get_days()))
            .map_err(|_| Issue::Invalid)?,
    );
    let secs = Duration::try_seconds(
        i64::from(span.get_hours()) * 3600 + span.get_minutes() * 60 + span.get_seconds(),
    )
    .ok_or(Issue::Invalid)?;
    match start {
        When::Date(d) if !s.contains('T') => {
            Ok(When::Date(d.checked_add_days(days).ok_or(Issue::Invalid)?))
        }
        When::Date(_) => Err(Issue::Invalid),
        When::Floating(w) => Ok(When::Floating(
            w.checked_add_days(days)
                .and_then(|d| d.checked_add_signed(secs))
                .ok_or(Issue::Invalid)?,
        )),
        When::Zoned { source, time } => {
            let civil = time
                .naive_local()
                .checked_add_days(days)
                .ok_or(Issue::Invalid)?;
            let base = if days == Days::new(0) {
                *time
            } else {
                zones.local(source, civil)?
            };
            let instant = base
                .with_timezone(&Utc)
                .checked_add_signed(secs)
                .ok_or(Issue::Invalid)?;
            Ok(When::Zoned {
                source: source.clone(),
                time: zones.instant(source, instant)?,
            })
        }
    }
}
pub(super) fn period(c: &Component<'_>, zones: &mut Zones<'_>) -> Parsed<Period> {
    let start = moment(prop(c, "DTSTART").ok_or(Issue::Invalid)?, zones)?;
    let end = match (prop(c, "DTEND"), value(c, "DURATION")) {
        (Some(_), Some(_)) => return Err(Issue::Invalid),
        (Some(p), None) => Some(moment(p, zones)?),
        (None, Some(d)) => Some(plus(&start, d, zones)?),
        (None, None) => None,
    };
    if let Some(e) = &end {
        let ordered = match (&start, e) {
            (When::Date(a), When::Date(b)) => a < b,
            (When::Floating(a), When::Floating(b)) => a < b,
            (When::Zoned { time: a, .. }, When::Zoned { time: b, .. }) => a < b,
            _ => false,
        };
        if !ordered {
            return Err(Issue::Invalid);
        }
    }
    Ok(Period { start, end })
}
