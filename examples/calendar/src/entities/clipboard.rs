//! Wayland clipboard & drag-and-drop multi-MIME payload codec (`wl_data_device` / `ext-data-control`).
//!
//! Offer ordering follows GDS Calendar's spec:
//! 1. `text/calendar;charset=utf-8`
//! 2. `text/calendar`
//! 3. `text/uri-list` (when backed by a local `.ics` file path)
//! 4. `text/plain;charset=utf-8` (localized human-readable event card)
use super::ics::{IcsDocument, IcsError};
use super::model::{CalendarEvent, CalendarId, OccurrenceSpan};
use chrono_tz::Tz;
use std::path::{Path, PathBuf};
use url::Url;

pub const MIME_ICAL_UTF8: &str = "text/calendar;charset=utf-8";
pub const MIME_ICAL: &str = "text/calendar";
pub const MIME_URI_LIST: &str = "text/uri-list";
pub const MIME_TEXT_UTF8: &str = "text/plain;charset=utf-8";

/// Language for the human-readable `text/plain;charset=utf-8` clipboard fallback card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ClipboardLocale {
    #[default]
    En,
    ZhCn,
}

/// One MIME representation advertised on a Wayland data source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardMimeEntry {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Ordered multi-MIME offer generated from a calendar event or resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardOffer {
    pub entries: Vec<ClipboardMimeEntry>,
}

impl ClipboardOffer {
    /// Builds a Wayland clipboard / DnD offer from a single event and optional backing `.ics` path.
    #[must_use]
    pub fn from_event(
        event: &CalendarEvent,
        display: Tz,
        locale: ClipboardLocale,
        source_file: Option<&Path>,
    ) -> Self {
        let doc = IcsDocument::new(event.itip_method, vec![event.clone()]);
        Self::from_resource(&doc, display, locale, source_file)
    }

    /// Builds a Wayland clipboard / DnD offer from a full resource (master + overrides).
    #[must_use]
    pub fn from_resource(
        doc: &IcsDocument,
        display: Tz,
        locale: ClipboardLocale,
        source_file: Option<&Path>,
    ) -> Self {
        let ics = doc.to_ics();
        let ics_bytes = ics.into_bytes();
        let mut entries = vec![
            ClipboardMimeEntry {
                mime: MIME_ICAL_UTF8,
                bytes: ics_bytes.clone(),
            },
            ClipboardMimeEntry {
                mime: MIME_ICAL,
                bytes: ics_bytes,
            },
        ];
        if let Some(path) = source_file
            && let Ok(uri) = Url::from_file_path(path)
        {
            entries.push(ClipboardMimeEntry {
                mime: MIME_URI_LIST,
                bytes: format!("{uri}\r\n").into_bytes(),
            });
        }
        let plain = doc
            .events
            .first()
            .map(|ev| format_human_card(ev, display, locale))
            .unwrap_or_default();
        entries.push(ClipboardMimeEntry {
            mime: MIME_TEXT_UTF8,
            bytes: plain.into_bytes(),
        });
        Self { entries }
    }

    /// Advertised MIME types in strict spec priority order.
    #[must_use]
    pub fn mimes(&self) -> Vec<&'static str> {
        self.entries.iter().map(|e| e.mime).collect()
    }

    /// Returns the raw payload for a requested MIME type (case-insensitive).
    #[must_use]
    pub fn payload(&self, mime: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|e| e.mime.eq_ignore_ascii_case(mime.trim()))
            .map(|e| e.bytes.as_slice())
    }

    #[must_use]
    pub fn ics_text(&self) -> Option<&str> {
        std::str::from_utf8(self.payload(MIME_ICAL_UTF8)?).ok()
    }

    #[must_use]
    pub fn plain_text(&self) -> Option<&str> {
        std::str::from_utf8(self.payload(MIME_TEXT_UTF8)?).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClipboardImportError {
    #[error("unsupported clipboard MIME type {0:?}")]
    UnsupportedMime(String),
    #[error("clipboard payload is empty")]
    EmptyPayload,
    #[error("clipboard payload is not valid UTF-8")]
    InvalidUtf8,
    #[error("clipboard payload contained no .ics files or webcal:// URIs")]
    NoCalendarTargets,
    #[error(transparent)]
    Ics(#[from] IcsError),
}

/// Decoded calendar payload accepted from Wayland clipboard paste or drag-and-drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardImport {
    IcsDocument(IcsDocument),
    FilePaths(Vec<PathBuf>),
    WebcalUris(Vec<String>),
    Mixed {
        files: Vec<PathBuf>,
        webcal_uris: Vec<String>,
    },
}

impl ClipboardImport {
    /// Parses incoming Wayland clipboard or DnD bytes according to `mime`.
    ///
    /// Supports `text/calendar` (with optional `charset` parameter), `text/uri-list` (`file://`
    /// `.ics` paths and `webcal://` / `webcals://` feeds), and `text/plain` (pasted raw
    /// `VCALENDAR` text or calendar URIs).
    ///
    /// # Errors
    ///
    /// Fails when `bytes` is empty, `mime` is unsupported, or no valid calendar payload/URI is found.
    pub fn parse(
        mime: &str,
        bytes: &[u8],
        target_calendar: &CalendarId,
    ) -> Result<Self, ClipboardImportError> {
        if bytes.is_empty() {
            return Err(ClipboardImportError::EmptyPayload);
        }
        let (essence, charset) = parse_mime(mime);
        match essence.as_str() {
            "text/calendar" => {
                let doc = match charset.as_deref() {
                    Some(cs)
                        if !cs.eq_ignore_ascii_case("utf-8")
                            && !cs.eq_ignore_ascii_case("utf8") =>
                    {
                        IcsDocument::parse_with_charset(bytes, cs, target_calendar)?
                    }
                    _ => IcsDocument::parse(bytes, target_calendar)?,
                };
                Ok(Self::IcsDocument(doc))
            }
            "text/uri-list" => {
                let text =
                    std::str::from_utf8(bytes).map_err(|_| ClipboardImportError::InvalidUtf8)?;
                parse_uri_lines(text)
            }
            "text/plain" => {
                let text =
                    std::str::from_utf8(bytes).map_err(|_| ClipboardImportError::InvalidUtf8)?;
                if text
                    .trim_start_matches('\u{feff}')
                    .trim_start()
                    .starts_with("BEGIN:VCALENDAR")
                {
                    let doc = IcsDocument::parse(bytes, target_calendar)?;
                    return Ok(Self::IcsDocument(doc));
                }
                parse_uri_lines(text)
            }
            _ => Err(ClipboardImportError::UnsupportedMime(mime.to_owned())),
        }
    }
}

fn parse_mime(raw: &str) -> (String, Option<String>) {
    let mut parts = raw.split(';');
    let essence = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    let mut charset = None;
    for param in parts {
        if let Some((k, v)) = param.split_once('=')
            && k.trim().eq_ignore_ascii_case("charset")
        {
            let cleaned = v.trim().trim_matches('"');
            if !cleaned.is_empty() {
                charset = Some(cleaned.to_owned());
            }
        }
    }
    (essence, charset)
}

fn parse_uri_lines(text: &str) -> Result<ClipboardImport, ClipboardImportError> {
    let mut files = Vec::new();
    let mut webcal_uris = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Ok(url) = Url::parse(trimmed) else {
            continue;
        };
        match url.scheme() {
            "webcal" | "webcals" => {
                if !webcal_uris.iter().any(|u| u == trimmed) {
                    webcal_uris.push(trimmed.to_owned());
                }
            }
            "file" => {
                if let Ok(path) = url.to_file_path()
                    && path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("ics"))
                    && !files.contains(&path)
                {
                    files.push(path);
                }
            }
            _ => {}
        }
    }
    match (files.is_empty(), webcal_uris.is_empty()) {
        (true, true) => Err(ClipboardImportError::NoCalendarTargets),
        (false, true) => Ok(ClipboardImport::FilePaths(files)),
        (true, false) => Ok(ClipboardImport::WebcalUris(webcal_uris)),
        (false, false) => Ok(ClipboardImport::Mixed { files, webcal_uris }),
    }
}

fn format_human_card(event: &CalendarEvent, display: Tz, locale: ClipboardLocale) -> String {
    let mut lines = Vec::new();
    let title = if event.summary.trim().is_empty() {
        match locale {
            ClipboardLocale::En => "(Untitled Event)",
            ClipboardLocale::ZhCn => "（无标题日程）",
        }
    } else {
        event.summary.trim()
    };
    lines.push(title.to_owned());

    let when = match event.timing.in_zone(display) {
        OccurrenceSpan::AllDay {
            start,
            end_exclusive,
        } => {
            let last = end_exclusive.pred_opt().unwrap_or(start).max(start);
            match locale {
                ClipboardLocale::En => {
                    if start == last {
                        format!("When: {} (All day)", start.format("%Y-%m-%d"))
                    } else {
                        format!(
                            "When: {} – {} (All day)",
                            start.format("%Y-%m-%d"),
                            last.format("%Y-%m-%d")
                        )
                    }
                }
                ClipboardLocale::ZhCn => {
                    if start == last {
                        format!("时间：{}（全天）", start.format("%Y-%m-%d"))
                    } else {
                        format!(
                            "时间：{} 至 {}（全天）",
                            start.format("%Y-%m-%d"),
                            last.format("%Y-%m-%d")
                        )
                    }
                }
            }
        }
        OccurrenceSpan::Timed { start, end } => {
            let same_day = start.date_naive() == end.date_naive();
            match locale {
                ClipboardLocale::En => {
                    if same_day {
                        format!(
                            "When: {} {}–{} ({})",
                            start.format("%Y-%m-%d"),
                            start.format("%H:%M"),
                            end.format("%H:%M"),
                            display.name()
                        )
                    } else {
                        format!(
                            "When: {} – {} ({})",
                            start.format("%Y-%m-%d %H:%M"),
                            end.format("%Y-%m-%d %H:%M"),
                            display.name()
                        )
                    }
                }
                ClipboardLocale::ZhCn => {
                    if same_day {
                        format!(
                            "时间：{} {}–{}（{}）",
                            start.format("%Y-%m-%d"),
                            start.format("%H:%M"),
                            end.format("%H:%M"),
                            display.name()
                        )
                    } else {
                        format!(
                            "时间：{} 至 {}（{}）",
                            start.format("%Y-%m-%d %H:%M"),
                            end.format("%Y-%m-%d %H:%M"),
                            display.name()
                        )
                    }
                }
            }
        }
    };
    lines.push(when);

    if !event.location.trim().is_empty() {
        let prefix = match locale {
            ClipboardLocale::En => "Location: ",
            ClipboardLocale::ZhCn => "地点：",
        };
        lines.push(format!("{prefix}{}", event.location.trim()));
    }
    if let Some(url) = &event.conference_url {
        let prefix = match locale {
            ClipboardLocale::En => "Meeting: ",
            ClipboardLocale::ZhCn => "会议链接：",
        };
        lines.push(format!("{prefix}{url}"));
    }
    if !event.description.trim().is_empty() {
        lines.push(String::new());
        lines.push(event.description.trim().to_owned());
    }
    lines.join("\n")
}
