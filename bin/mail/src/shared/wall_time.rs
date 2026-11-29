//! Local wall-clock choices used by scheduled mail and reminders.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Local, LocalResult, NaiveDateTime, TimeZone, Utc};

pub(crate) struct Moment {
    pub due: i64,
    pub wall: String,
    pub zone: String,
}
pub(crate) fn local_zone() -> String {
    let configured = std::env::var("TZ").ok();
    let file = if configured.is_none() {
        std::fs::canonicalize("/etc/localtime").ok()
    } else {
        None
    };
    let named = configured
        .as_deref()
        .map(|v| v.trim_start_matches(':'))
        .and_then(|v| v.parse::<chrono_tz::Tz>().ok())
        .or_else(|| {
            file.as_deref()?
                .to_str()?
                .split_once("/zoneinfo/")?
                .1
                .parse()
                .ok()
        });
    named
        .map(|tz| tz.name().to_owned())
        .or_else(|| jiff::tz::TimeZone::system().iana_name().map(str::to_owned))
        .unwrap_or_else(|| Local::now().format("%Z").to_string())
}
fn date(text: &str) -> Result<NaiveDateTime> {
    let text = text.trim().replace('T', " ");
    ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"]
        .iter()
        .find_map(|fmt| NaiveDateTime::parse_from_str(&text, fmt).ok())
        .context("Enter a local date and time (YYYY-MM-DD HH:MM)")
}
fn candidates<T: TimeZone>(raw: NaiveDateTime, tz: &T, name: &str) -> Vec<Moment>
where
    T::Offset: std::fmt::Display,
{
    let candidates = match tz.from_local_datetime(&raw) {
        LocalResult::None => vec![],
        LocalResult::Single(a) => vec![a],
        LocalResult::Ambiguous(a, b) => vec![a, b],
    };
    candidates
        .into_iter()
        .map(|v| Moment {
            due: v.timestamp(),
            wall: v.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
            zone: name.to_owned(),
        })
        .collect()
}
impl Moment {
    pub(crate) fn local_options(text: &str) -> Result<Vec<Self>> {
        let raw = date(text)?;
        let zone = local_zone();
        let values = if let Ok(tz) = zone.parse::<chrono_tz::Tz>() {
            candidates(raw, &tz, &zone)
        } else {
            candidates(raw, &Local, &zone)
        };
        ensure!(
            !values.is_empty(),
            "This local time does not exist because the clocks move forward"
        );
        Ok(values)
    }
    pub(crate) fn from_cli(text: &str) -> Result<Self> {
        let plan = if let Ok(at) = DateTime::parse_from_rfc3339(text) {
            let wall = at.format("%Y-%m-%d %H:%M:%S %:z").to_string();
            Self {
                due: at.timestamp(),
                wall,
                zone: at.offset().to_string(),
            }
        } else {
            let mut options = Self::local_options(text)?;
            ensure!(
                options.len() == 1,
                "This local time occurs twice. Specify an RFC 3339 time with the intended UTC offset"
            );
            options.remove(0)
        };
        ensure!(
            plan.due > Utc::now().timestamp(),
            "Select a time in the future"
        );
        Ok(plan)
    }
}

#[cfg(test)]
mod tests;
