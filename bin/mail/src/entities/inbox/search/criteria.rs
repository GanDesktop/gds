use super::Filters;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate};
use serde::{Deserialize, Serialize};

/// Dates without a time use UTC midnight. A timestamp must state its offset.
fn boundary(value: &str) -> Result<Option<i64>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if let Ok(day) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Ok(Some(
            day.and_time(chrono::NaiveTime::MIN).and_utc().timestamp(),
        ));
    }
    Ok(Some(
        DateTime::parse_from_rfc3339(value)
            .context("Use YYYY-MM-DD (UTC) or an ISO timestamp with its UTC offset")?
            .timestamp(),
    ))
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Criteria {
    pub sender: String,
    pub recipient: String,
    pub subject: String,
    pub since: String,
    pub before: String,
    pub unread: bool,
    pub attachments: bool,
}

impl Criteria {
    pub(crate) fn filters(&self) -> Result<Filters> {
        let since = boundary(&self.since)?;
        let before = boundary(&self.before)?;
        ensure!(
            !matches!((since,before),(Some(a),Some(b)) if a>=b),
            "The start must be earlier than the end"
        );
        Ok(Filters {
            sender: self.sender.trim().into(),
            recipient: self.recipient.trim().into(),
            subject: self.subject.trim().into(),
            since,
            before,
            unread: self.unread,
            attachments: self.attachments,
        })
    }
}
