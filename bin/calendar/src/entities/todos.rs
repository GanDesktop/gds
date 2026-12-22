//! RFC 5545 §3.6.2 `VTODO` tasks stored in vdir `.ics` files alongside `VEVENT`s.
use super::ics::read::{
    param, parse_utc_stamp, prop, prop_value, split_unescaped_commas, unescape_text,
    unfold_and_decode, validate_structure,
};
use super::ics::write::{escape_text, fold_line, sanitize_inline};
use super::ics::zones::{Zones, parse_datetime, resolve_iana};
use super::ics::{IcsError, PRODID};
use super::model::{CalendarId, EventUid, resolve_local};
use super::vdir::{VdirError, sanitize_uid_filename};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use icalendar::parser::Component;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// RFC 5545 §3.8.1.11 `VTODO` status values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TodoStatus {
    #[default]
    NeedsAction,
    InProcess,
    Completed,
    Cancelled,
}

impl TodoStatus {
    #[must_use]
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::NeedsAction => "NEEDS-ACTION",
            Self::InProcess => "IN-PROCESS",
            Self::Completed => "COMPLETED",
            Self::Cancelled => "CANCELLED",
        }
    }
}

/// Due deadline of a `VTODO`, keeping RFC 5545 `DATE`, floating, and zoned forms distinct.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TodoDue {
    Date(NaiveDate),
    Floating(NaiveDateTime),
    Zoned {
        at: DateTime<FixedOffset>,
        tzid: String,
    },
}

impl TodoDue {
    #[must_use]
    pub fn due_utc(&self, display: Tz) -> DateTime<Utc> {
        match self {
            Self::Date(d) => {
                // Date-only due deadlines expire at the end of that local calendar day.
                let next = d.succ_opt().unwrap_or(*d);
                resolve_local(display, next.and_time(NaiveTime::MIN)).with_timezone(&Utc)
            }
            Self::Floating(dt) => resolve_local(display, *dt).with_timezone(&Utc),
            Self::Zoned { at, .. } => at.with_timezone(&Utc),
        }
    }
}

/// One RFC 5545 `VTODO` task item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub uid: EventUid,
    pub calendar_id: CalendarId,
    pub summary: String,
    pub description: String,
    pub status: TodoStatus,
    /// RFC 5545 priority: `0` = undefined, `1` = highest .. `9` = lowest.
    pub priority: u8,
    pub due: Option<TodoDue>,
    /// Completion progress `0..=100`.
    pub percent_complete: u8,
    pub categories: Vec<String>,
    pub completed_at: Option<DateTime<Utc>>,
    pub last_modified: Option<DateTime<Utc>>,
}

impl TodoItem {
    #[must_use]
    pub fn new(uid: EventUid, calendar_id: CalendarId, summary: impl Into<String>) -> Self {
        Self {
            uid,
            calendar_id,
            summary: summary.into(),
            description: String::new(),
            status: TodoStatus::NeedsAction,
            priority: 0,
            due: None,
            percent_complete: 0,
            categories: Vec::new(),
            completed_at: None,
            last_modified: None,
        }
    }

    pub fn set_completed(&mut self, completed: bool, now: DateTime<Utc>) {
        if completed {
            self.status = TodoStatus::Completed;
            self.percent_complete = 100;
            self.completed_at = Some(now);
        } else {
            self.status = TodoStatus::NeedsAction;
            self.percent_complete = 0;
            self.completed_at = None;
        }
        self.last_modified = Some(now);
    }

    #[must_use]
    pub fn is_overdue(&self, now: DateTime<Utc>, display: Tz) -> bool {
        if matches!(self.status, TodoStatus::Completed | TodoStatus::Cancelled) {
            return false;
        }
        self.due
            .as_ref()
            .is_some_and(|due| due.due_utc(display) < now)
    }

    /// Serializes this `VTODO` as a standalone RFC 5545 `.ics` file folded at 75 octets.
    #[must_use]
    pub fn to_ics(&self) -> String {
        let mut lines = vec![
            "BEGIN:VCALENDAR".to_owned(),
            "VERSION:2.0".to_owned(),
            format!("PRODID:{PRODID}"),
            "CALSCALE:GREGORIAN".to_owned(),
            "BEGIN:VTODO".to_owned(),
            format!("UID:{}", sanitize_inline(self.uid.as_str())),
            format!(
                "DTSTAMP:{}",
                self.last_modified
                    .unwrap_or_else(Utc::now)
                    .format("%Y%m%dT%H%M%SZ")
            ),
            format!("SUMMARY:{}", escape_text(&self.summary)),
            format!("STATUS:{}", self.status.as_ical()),
        ];
        if !self.description.is_empty() {
            lines.push(format!("DESCRIPTION:{}", escape_text(&self.description)));
        }
        if self.priority > 0 {
            lines.push(format!("PRIORITY:{}", self.priority.min(9)));
        }
        lines.push(format!(
            "PERCENT-COMPLETE:{}",
            self.percent_complete.min(100)
        ));
        if let Some(due) = &self.due {
            lines.push(format_due(due));
        }
        if let Some(done) = self.completed_at {
            lines.push(format!("COMPLETED:{}", done.format("%Y%m%dT%H%M%SZ")));
        }
        if !self.categories.is_empty() {
            let joined = self
                .categories
                .iter()
                .map(|c| escape_text(c))
                .collect::<Vec<_>>()
                .join(",");
            lines.push(format!("CATEGORIES:{joined}"));
        }
        if let Some(modified) = self.last_modified {
            lines.push(format!(
                "LAST-MODIFIED:{}",
                modified.format("%Y%m%dT%H%M%SZ")
            ));
        }
        lines.push("END:VTODO".to_owned());
        lines.push("END:VCALENDAR".to_owned());

        let mut out = String::new();
        for line in &lines {
            fold_line(&mut out, line);
        }
        out
    }

    /// Parses every `VTODO` component found in raw `.ics` bytes.
    ///
    /// # Errors
    ///
    /// Fails if the payload exceeds limits, is invalid UTF-8, or is malformed iCalendar.
    pub fn parse_ics(bytes: &[u8], calendar_id: &CalendarId) -> Result<Vec<Self>, IcsError> {
        let decoded = unfold_and_decode(bytes, None)?;
        validate_structure(&decoded)?;
        let docs = icalendar::parser::read_calendar_simple(&decoded)
            .map_err(|e| IcsError::Malformed(format!("{e:?}")))?;
        let mut out = Vec::new();
        for doc in docs {
            if !doc.name.as_str().eq_ignore_ascii_case("VCALENDAR") {
                continue;
            }
            let mut zones = Zones::new(&doc);
            for c in doc
                .components
                .iter()
                .filter(|c| c.name.as_str().eq_ignore_ascii_case("VTODO"))
            {
                if let Some(item) = parse_vtodo(c, calendar_id, &mut zones) {
                    out.push(item);
                }
            }
        }
        Ok(out)
    }
}

/// Persistence helpers for `VTODO` items stored inside a standard `vdir` root.
pub struct TodoRepository;

impl TodoRepository {
    /// Scans all `<root>/<collection>/*.ics` files and collects every valid `VTODO`.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors reading `root`.
    pub fn load_from_vdir(root: &Path) -> Result<Vec<TodoItem>, VdirError> {
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        let mut dirs: Vec<_> = fs::read_dir(root)
            .map_err(|source| VdirError::Io {
                path: root.to_path_buf(),
                source,
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| VdirError::Io {
                path: root.to_path_buf(),
                source,
            })?;
        dirs.sort_by_key(fs::DirEntry::file_name);

        for dir_entry in dirs {
            let dir = dir_entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(slug) = dir_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(cal_id) = CalendarId::from_str(&slug) else {
                continue;
            };
            let mut files: Vec<_> = fs::read_dir(&dir)
                .map_err(|source| VdirError::Io {
                    path: dir.clone(),
                    source,
                })?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|source| VdirError::Io {
                    path: dir.clone(),
                    source,
                })?;
            files.sort_by_key(fs::DirEntry::file_name);

            for file_entry in files {
                let path = file_entry.path();
                if !path.is_file()
                    || path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_none_or(|e| !e.eq_ignore_ascii_case("ics"))
                {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                if let Ok(parsed) = TodoItem::parse_ics(&bytes, &cal_id) {
                    items.extend(parsed);
                }
            }
        }
        items.sort_by(|a, b| {
            let prio = |p: u8| if p == 0 { 10 } else { p };
            (prio(a.priority), &a.summary, a.uid.as_str()).cmp(&(
                prio(b.priority),
                &b.summary,
                b.uid.as_str(),
            ))
        });
        Ok(items)
    }

    /// Atomically writes `todo` to `<root>/<calendar_id>/<sanitized_uid>.ics`.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors.
    pub fn save_to_vdir(root: &Path, todo: &TodoItem) -> Result<PathBuf, VdirError> {
        let dir = root.join(todo.calendar_id.as_str());
        fs::create_dir_all(&dir).map_err(|source| VdirError::Io {
            path: dir.clone(),
            source,
        })?;
        let target = dir.join(format!("{}.ics", sanitize_uid_filename(&todo.uid)));
        let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(|source| VdirError::Io {
            path: dir.clone(),
            source,
        })?;
        tmp.write_all(todo.to_ics().as_bytes())
            .map_err(|source| VdirError::Io {
                path: target.clone(),
                source,
            })?;
        tmp.as_file().sync_all().map_err(|source| VdirError::Io {
            path: target.clone(),
            source,
        })?;
        tmp.persist(&target).map_err(|e| VdirError::Io {
            path: target.clone(),
            source: e.error,
        })?;
        if let Ok(handle) = File::open(&dir) {
            let _ = handle.sync_all();
        }
        Ok(target)
    }

    /// Deletes `<root>/<calendar_id>/<sanitized_uid>.ics` if present.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors other than `NotFound`.
    pub fn delete_from_vdir(
        root: &Path,
        calendar_id: &CalendarId,
        uid: &EventUid,
    ) -> Result<(), VdirError> {
        let target = root
            .join(calendar_id.as_str())
            .join(format!("{}.ics", sanitize_uid_filename(uid)));
        match fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(VdirError::Io {
                path: target,
                source,
            }),
        }
    }
}

fn parse_vtodo(
    c: &Component<'_>,
    calendar_id: &CalendarId,
    zones: &mut Zones<'_>,
) -> Option<TodoItem> {
    let uid = EventUid::from_str(prop_value(c, "UID")?).ok()?;
    let summary = prop_value(c, "SUMMARY")
        .map(unescape_text)
        .unwrap_or_default();
    let description = prop_value(c, "DESCRIPTION")
        .map(unescape_text)
        .unwrap_or_default();
    let status = match prop_value(c, "STATUS")
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("IN-PROCESS") => TodoStatus::InProcess,
        Some("COMPLETED") => TodoStatus::Completed,
        Some("CANCELLED") => TodoStatus::Cancelled,
        _ => TodoStatus::NeedsAction,
    };
    let priority = prop_value(c, "PRIORITY")
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map_or(0, |p| p.min(9));
    let percent_complete = prop_value(c, "PERCENT-COMPLETE")
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map_or(
            if status == TodoStatus::Completed {
                100
            } else {
                0
            },
            |p| p.min(100),
        );
    let due = prop(c, "DUE").and_then(|p| parse_due(p, zones));
    let completed_at = prop_value(c, "COMPLETED").and_then(parse_utc_stamp);
    let last_modified = prop_value(c, "LAST-MODIFIED")
        .or_else(|| prop_value(c, "DTSTAMP"))
        .and_then(parse_utc_stamp);

    let mut categories = Vec::new();
    for p in c
        .properties
        .iter()
        .filter(|p| p.name.as_str().eq_ignore_ascii_case("CATEGORIES"))
    {
        for cat in split_unescaped_commas(p.val.as_str()) {
            let trimmed = cat.trim();
            if !trimmed.is_empty() && !categories.iter().any(|x| x == trimmed) {
                categories.push(trimmed.to_owned());
            }
        }
    }

    Some(TodoItem {
        uid,
        calendar_id: calendar_id.clone(),
        summary,
        description,
        status,
        priority,
        due,
        percent_complete,
        categories,
        completed_at,
        last_modified,
    })
}

fn parse_due(p: &icalendar::parser::Property<'_>, zones: &mut Zones<'_>) -> Option<TodoDue> {
    let raw = p.val.as_str().trim();
    let val_type = param(p, "VALUE");
    let tzid = param(p, "TZID");
    if val_type.is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || (val_type.is_none() && tzid.is_none() && raw.len() == 8)
    {
        return NaiveDate::parse_from_str(raw, "%Y%m%d")
            .ok()
            .map(TodoDue::Date);
    }
    if let Some(utc) = raw.strip_suffix('Z') {
        let dt = parse_datetime(utc).ok()?.and_utc().fixed_offset();
        return Some(TodoDue::Zoned {
            at: dt,
            tzid: "UTC".to_owned(),
        });
    }
    let wall = parse_datetime(raw).ok()?;
    match tzid {
        Some(id) => {
            let at = zones.local(id, wall).ok()?;
            Some(TodoDue::Zoned {
                at,
                tzid: id.to_owned(),
            })
        }
        None => Some(TodoDue::Floating(wall)),
    }
}

fn format_due(due: &TodoDue) -> String {
    match due {
        TodoDue::Date(d) => format!("DUE;VALUE=DATE:{}", d.format("%Y%m%d")),
        TodoDue::Floating(dt) => format!("DUE:{}", dt.format("%Y%m%dT%H%M%S")),
        TodoDue::Zoned { at, tzid } => {
            if tzid.eq_ignore_ascii_case("UTC") {
                format!("DUE:{}", at.with_timezone(&Utc).format("%Y%m%dT%H%M%SZ"))
            } else if let Some(tz) = resolve_iana(tzid) {
                format!(
                    "DUE;TZID={}:{}",
                    tz.name(),
                    at.with_timezone(&tz).format("%Y%m%dT%H%M%S")
                )
            } else {
                format!("DUE;TZID={tzid}:{}", at.format("%Y%m%dT%H%M%S"))
            }
        }
    }
}
