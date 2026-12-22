//! Cloud calendar provider facade (Google Calendar API v3, Microsoft 365 Graph),
//! persistent cloud sync state, conflict reporting, and closed [`SyncProvider`] dispatch.

pub mod google;
pub mod microsoft;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use google::{GOOGLE_API_BASE, GoogleCalendarClient};
#[allow(unused_imports)]
pub use microsoft::{GRAPH_API_BASE, MicrosoftGraphClient};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::accounts::AccountKind;
use super::caldav::{CalDavClient, HttpAuth, HttpMethod, send_http_request};
use super::ics::IcsDocument;
use super::model::{
    CalendarCollection, CalendarColor, CalendarEvent, CalendarId, EditScope, EventUid,
    OccurrenceKey, PaletteRole, RecurrenceRule, RecurrenceSpec, Rgb,
};
use super::rscale::{DEFAULT_CLOUD_FALLBACK_YEARS, expand_rscale_for_cloud_fallback};
use super::store::{CalendarStore, ChangeSet, StoreError};
use super::vdir::{VdirError, VdirRepository};

/// Errors produced by cloud calendar API providers.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("HTTP {status}: {detail}")]
    Http { status: u16, detail: String },
    #[error("transport error: {0}")]
    Transport(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("provider parse error: {0}")]
    Parse(String),
    #[error("sync token or delta link expired (HTTP 410)")]
    Gone,
    #[error("remote conflict on {remote_id} (etag: {remote_etag:?})")]
    Conflict {
        remote_id: String,
        remote_etag: Option<String>,
    },
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vdir(#[from] VdirError),
    #[error("cloud sync state I/O error at {path}: {detail}")]
    StateIo { path: PathBuf, detail: String },
}

/// Metadata for a discovered remote Google or Microsoft 365 calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCloudCalendar {
    pub remote_id: String,
    pub slug: CalendarId,
    pub display_name: String,
    pub description: String,
    pub color: Option<Rgb>,
    pub read_only: bool,
    pub is_primary: bool,
}

/// Per-UID sync tracking entry persisted to disk across cloud sync passes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudItemState {
    pub remote_id: String,
    pub etag: String,
    pub local_hash: String,
}

/// Persistent sync token / delta link and item ETag map for one cloud calendar collection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudCollectionState {
    pub remote_id: String,
    pub sync_token: Option<String>,
    pub delta_link: Option<String>,
    pub items: BTreeMap<String, CloudItemState>,
}

/// On-disk JSON sync state shared across all collections of one cloud account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSyncState {
    pub collections: BTreeMap<String, CloudCollectionState>,
}

impl CloudSyncState {
    /// Loads cloud sync state from `path`; a missing file yields an empty state.
    ///
    /// # Errors
    ///
    /// Fails on I/O or JSON parse errors.
    pub fn load(path: &Path) -> Result<Self, ProviderError> {
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| ProviderError::StateIo {
                path: path.to_path_buf(),
                detail: err.to_string(),
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(ProviderError::StateIo {
                path: path.to_path_buf(),
                detail: err.to_string(),
            }),
        }
    }

    /// Atomically persists cloud sync state as pretty JSON to `path`.
    ///
    /// # Errors
    ///
    /// Fails on serialization or filesystem persistence errors.
    pub fn save(&self, path: &Path) -> Result<(), ProviderError> {
        let json = serde_json::to_string_pretty(self).map_err(|err| ProviderError::StateIo {
            path: path.to_path_buf(),
            detail: err.to_string(),
        })?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| ProviderError::StateIo {
                path: parent.to_path_buf(),
                detail: err.to_string(),
            })?;
        }
        let mut tmp =
            tempfile::NamedTempFile::new_in(parent).map_err(|err| ProviderError::StateIo {
                path: parent.to_path_buf(),
                detail: err.to_string(),
            })?;
        tmp.write_all(json.as_bytes())
            .map_err(|err| ProviderError::StateIo {
                path: path.to_path_buf(),
                detail: err.to_string(),
            })?;
        tmp.as_file()
            .sync_all()
            .map_err(|err| ProviderError::StateIo {
                path: path.to_path_buf(),
                detail: err.to_string(),
            })?;
        tmp.persist(path).map_err(|err| ProviderError::StateIo {
            path: path.to_path_buf(),
            detail: err.error.to_string(),
        })?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

/// Concurrent local and remote edit detected during cloud calendar synchronization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudSyncConflict {
    pub calendar_id: CalendarId,
    pub uid: EventUid,
    pub remote_id: String,
    pub local_etag: String,
    pub remote_etag: Option<String>,
}

/// Summary of one cloud calendar synchronization pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudSyncReport {
    pub pulled: usize,
    pub pushed: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub conflicts: Vec<CloudSyncConflict>,
    pub changes: ChangeSet,
}

/// Closed dispatch enum across all supported synchronization backends.
#[derive(Debug, Clone)]
pub enum SyncProvider {
    CalDav(CalDavClient),
    Google(GoogleCalendarClient),
    Microsoft(MicrosoftGraphClient),
    Webcal(CalDavClient),
}

impl SyncProvider {
    #[must_use]
    pub fn for_kind(kind: AccountKind) -> Self {
        match kind {
            AccountKind::CalDav => Self::CalDav(CalDavClient::new()),
            AccountKind::Google => Self::Google(GoogleCalendarClient::new()),
            AccountKind::Microsoft => Self::Microsoft(MicrosoftGraphClient::new()),
            AccountKind::Webcal => Self::Webcal(CalDavClient::new()),
        }
    }
}

pub(super) fn canonical_event_hash(doc: &IcsDocument) -> String {
    let mut normalized = String::new();
    for line in doc.to_ics().lines() {
        if !line.starts_with("DTSTAMP:") {
            normalized.push_str(line);
            normalized.push('\n');
        }
    }
    sha256_hex(normalized.as_bytes())
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub(super) fn normalize_etag(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_weak = trimmed
        .strip_prefix("W/")
        .or_else(|| trimmed.strip_prefix("w/"))
        .unwrap_or(trimmed);
    without_weak.trim_matches('"').to_owned()
}

pub(super) fn format_if_match(etag: &str) -> String {
    format!("\"{}\"", normalize_etag(etag))
}

pub(super) fn percent_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub(super) fn percent_encode_query(raw: &str) -> String {
    url::form_urlencoded::byte_serialize(raw.as_bytes()).collect()
}

pub(super) fn unique_slug(
    prefix: &str,
    name_or_id: &str,
    used: &mut HashSet<String>,
) -> CalendarId {
    let base = CalendarId::slugify(&format!("{prefix}-{name_or_id}"));
    if used.insert(base.as_str().to_owned()) {
        return base;
    }
    for n in 2..1000 {
        let suffix = format!("-{n}");
        let max_prefix = 64_usize.saturating_sub(suffix.len());
        let stem: String = base.as_str().chars().take(max_prefix).collect();
        let candidate_str = format!("{}{suffix}", stem.trim_end_matches('-'));
        if used.insert(candidate_str.clone())
            && let Ok(id) = CalendarId::from_str(&candidate_str)
        {
            return id;
        }
    }
    base
}

pub(super) fn ensure_local_collection(
    remote: &RemoteCloudCalendar,
    store: &mut CalendarStore,
    vdir: Option<&mut VdirRepository>,
) -> Result<(), ProviderError> {
    if store.collection(&remote.slug).is_some() {
        return Ok(());
    }
    let color = remote.color.map_or_else(
        || CalendarColor::from(PaletteRole::Blue),
        CalendarColor::from,
    );
    let mut col = CalendarCollection::local(remote.slug.clone(), &remote.display_name, color);
    col.description = remote.description.clone();
    col.read_only = remote.read_only;
    if let Some(repo) = vdir {
        repo.save_collection(&col)?;
    }
    store.upsert_collection(col);
    Ok(())
}

pub(super) fn map_http_error(status: u16, body: &[u8]) -> ProviderError {
    let detail = String::from_utf8_lossy(body).into_owned();
    match status {
        401 => ProviderError::Auth(detail),
        410 => ProviderError::Gone,
        _ => ProviderError::Http { status, detail },
    }
}

pub(super) fn snapshot_local_hashes(
    store: &CalendarStore,
    slug: &CalendarId,
) -> (HashSet<EventUid>, HashMap<String, (EventUid, String)>) {
    let local_uids: HashSet<EventUid> = store
        .events()
        .iter()
        .filter(|e| &e.calendar_id == slug)
        .map(|e| e.uid.clone())
        .collect();
    let mut hashes = HashMap::with_capacity(local_uids.len());
    for uid in &local_uids {
        if let Some(doc) = store.export_resource(uid) {
            hashes.insert(
                uid.as_str().to_owned(),
                (uid.clone(), canonical_event_hash(&doc)),
            );
        }
    }
    (local_uids, hashes)
}

pub(super) fn lookup_tracked_uid(
    col_state: &CloudCollectionState,
    local_hashes: &HashMap<String, (EventUid, String)>,
    ical_uid: Option<&str>,
    remote_id: &str,
) -> Option<String> {
    if let Some(uid) = ical_uid.filter(|s| !s.is_empty())
        && (col_state.items.contains_key(uid) || local_hashes.contains_key(uid))
    {
        return Some(uid.to_owned());
    }
    col_state
        .items
        .iter()
        .find(|(_, item)| item.remote_id == remote_id)
        .map(|(uid, _)| uid.clone())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_remote_tombstone(
    calendar_id: &CalendarId,
    uid_key: &str,
    remote_id: &str,
    col_state: &mut CloudCollectionState,
    local_hashes: &HashMap<String, (EventUid, String)>,
    store: &mut CalendarStore,
    report: &mut CloudSyncReport,
    conflicted_uids: &mut HashSet<String>,
    handled_remote_uids: &mut HashSet<String>,
) -> Result<(), ProviderError> {
    handled_remote_uids.insert(uid_key.to_owned());
    let Ok(uid) = EventUid::from_str(uid_key) else {
        col_state.items.remove(uid_key);
        return Ok(());
    };
    let locally_dirty = match (col_state.items.get(uid_key), local_hashes.get(uid_key)) {
        (Some(prev), Some((_, cur_hash))) => cur_hash != &prev.local_hash,
        _ => false,
    };
    if locally_dirty {
        let local_etag = col_state
            .items
            .get(uid_key)
            .map(|s| s.etag.clone())
            .unwrap_or_default();
        report.conflicts.push(CloudSyncConflict {
            calendar_id: calendar_id.clone(),
            uid,
            remote_id: remote_id.to_owned(),
            local_etag,
            remote_etag: None,
        });
        conflicted_uids.insert(uid_key.to_owned());
        return Ok(());
    }
    if local_hashes.contains_key(uid_key) {
        let del = store.delete(&uid, EditScope::Series, Utc::now())?;
        report.changes.merge(del);
        report.deleted_local += 1;
    }
    col_state.items.remove(uid_key);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_remote_event(
    calendar_id: &CalendarId,
    event: CalendarEvent,
    remote_id: String,
    etag: String,
    col_state: &mut CloudCollectionState,
    local_hashes: &HashMap<String, (EventUid, String)>,
    store: &mut CalendarStore,
    report: &mut CloudSyncReport,
    conflicted_uids: &mut HashSet<String>,
    handled_remote_uids: &mut HashSet<String>,
) -> Result<(), ProviderError> {
    let uid = event.uid.clone();
    let uid_key = uid.as_str().to_owned();
    if let Some(prev) = col_state.items.get(&uid_key)
        && !etag.is_empty()
        && prev.etag == etag
    {
        return Ok(());
    }
    handled_remote_uids.insert(uid_key.clone());

    let locally_dirty = match (col_state.items.get(&uid_key), local_hashes.get(&uid_key)) {
        (Some(prev), Some((_, cur_hash))) => cur_hash != &prev.local_hash,
        (None, Some(_)) => true,
        _ => false,
    };
    if locally_dirty {
        let local_etag = col_state
            .items
            .get(&uid_key)
            .map(|s| s.etag.clone())
            .unwrap_or_default();
        report.conflicts.push(CloudSyncConflict {
            calendar_id: calendar_id.clone(),
            uid,
            remote_id,
            local_etag,
            remote_etag: (!etag.is_empty()).then_some(etag),
        });
        conflicted_uids.insert(uid_key);
        return Ok(());
    }

    let doc = IcsDocument::new(None, vec![event]);
    let changes = store.import(doc, calendar_id)?;
    report.changes.merge(changes);
    report.pulled += 1;

    let post_hash = store
        .export_resource(&uid)
        .map(|d| canonical_event_hash(&d))
        .unwrap_or_default();
    col_state.items.insert(
        uid_key,
        CloudItemState {
            remote_id,
            etag,
            local_hash: post_hash,
        },
    );
    Ok(())
}

pub(super) fn pending_local_pushes(
    local_hashes: &HashMap<String, (EventUid, String)>,
    col_state: &CloudCollectionState,
    handled_remote_uids: &HashSet<String>,
    conflicted_uids: &HashSet<String>,
) -> Vec<(String, EventUid, String)> {
    let mut items: Vec<(String, EventUid, String)> = local_hashes
        .iter()
        .filter(|(uid_key, _)| {
            !handled_remote_uids.contains(*uid_key) && !conflicted_uids.contains(*uid_key)
        })
        .filter(|(uid_key, (_, cur_hash))| {
            col_state
                .items
                .get(*uid_key)
                .is_none_or(|prev| prev.local_hash != *cur_hash)
        })
        .map(|(k, (uid, hash))| (k.clone(), uid.clone(), hash.clone()))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
}

pub(super) fn pending_local_deletes(
    local_uids: &HashSet<EventUid>,
    col_state: &CloudCollectionState,
    handled_remote_uids: &HashSet<String>,
    conflicted_uids: &HashSet<String>,
) -> Vec<(String, CloudItemState)> {
    col_state
        .items
        .iter()
        .filter(|(uid_key, _)| {
            !handled_remote_uids.contains(*uid_key)
                && !conflicted_uids.contains(*uid_key)
                && !local_uids.iter().any(|u| u.as_str() == uid_key.as_str())
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Converts any RFC 7529 non-Gregorian `RSCALE` rule into concrete Gregorian `RDATE` lines
/// without ever emitting `RSCALE=`.
pub(super) fn cloud_fallback_event(event: &CalendarEvent) -> CalendarEvent {
    expand_rscale_for_cloud_fallback(event, DEFAULT_CLOUD_FALLBACK_YEARS)
}

pub(super) fn parse_rfc3339_or_naive(raw: &str, tz: Tz) -> Option<DateTime<FixedOffset>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt);
    }
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .map(|naive| super::model::resolve_local(tz, naive).fixed_offset())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn push_json_changes(
    auth: &HttpAuth,
    events_base_url: &str,
    tls_config: Option<&std::sync::Arc<rustls::ClientConfig>>,
    remote: &RemoteCloudCalendar,
    store: &CalendarStore,
    col_state: &mut CloudCollectionState,
    local_uids: &HashSet<EventUid>,
    local_hashes: &HashMap<String, (EventUid, String)>,
    handled_remote_uids: &HashSet<String>,
    conflicted_uids: &HashSet<String>,
    report: &mut CloudSyncReport,
    serialize_event: fn(&CalendarEvent) -> Result<Vec<u8>, ProviderError>,
    parse_saved: fn(&[u8]) -> (Option<String>, Option<String>),
) -> Result<(), ProviderError> {
    let to_push = pending_local_pushes(
        local_hashes,
        col_state,
        handled_remote_uids,
        conflicted_uids,
    );
    for (uid_key, uid, cur_hash) in to_push {
        let Some(ev) = store.find(&uid, None) else {
            continue;
        };
        let export_ev = cloud_fallback_event(&ev);
        let payload = serialize_event(&export_ev)?;
        let existing = col_state.items.get(&uid_key).cloned();
        let (method, url, if_match) = match &existing {
            Some(prev) => (
                HttpMethod::Patch,
                format!(
                    "{events_base_url}/{}",
                    percent_encode_segment(&prev.remote_id)
                ),
                (!prev.etag.is_empty()).then(|| format_if_match(&prev.etag)),
            ),
            None => (HttpMethod::Post, events_base_url.to_owned(), None),
        };
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ];
        if let Some(tag) = if_match.as_deref() {
            headers.push(("If-Match", tag));
        }
        let resp = send_http_request(method, &url, Some(auth), &headers, &payload, tls_config)
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        if resp.status == 412 {
            report.conflicts.push(CloudSyncConflict {
                calendar_id: remote.slug.clone(),
                uid,
                remote_id: existing
                    .as_ref()
                    .map(|e| e.remote_id.clone())
                    .unwrap_or_default(),
                local_etag: existing.map(|e| e.etag).unwrap_or_default(),
                remote_etag: resp.header("etag").map(normalize_etag),
            });
            continue;
        }
        if !(200..300).contains(&resp.status) {
            return Err(map_http_error(resp.status, &resp.body));
        }
        let (saved_id, saved_etag) = parse_saved(&resp.body);
        let remote_id = saved_id
            .filter(|s| !s.is_empty())
            .or_else(|| existing.as_ref().map(|e| e.remote_id.clone()))
            .unwrap_or_else(|| uid_key.clone());
        let new_etag = saved_etag
            .as_deref()
            .or_else(|| resp.header("etag"))
            .map(normalize_etag)
            .unwrap_or_else(|| sha256_hex(&resp.body));
        col_state.items.insert(
            uid_key,
            CloudItemState {
                remote_id,
                etag: new_etag,
                local_hash: cur_hash,
            },
        );
        report.pushed += 1;
    }

    for (uid_key, prev) in
        pending_local_deletes(local_uids, col_state, handled_remote_uids, conflicted_uids)
    {
        let url = format!(
            "{events_base_url}/{}",
            percent_encode_segment(&prev.remote_id)
        );
        let if_match = (!prev.etag.is_empty()).then(|| format_if_match(&prev.etag));
        let mut headers = Vec::new();
        if let Some(tag) = if_match.as_deref() {
            headers.push(("If-Match", tag));
        }
        let resp = send_http_request(
            HttpMethod::Delete,
            &url,
            Some(auth),
            &headers,
            &[],
            tls_config,
        )
        .await
        .map_err(|err| ProviderError::Transport(err.to_string()))?;
        if resp.status == 412 {
            if let Ok(uid) = EventUid::from_str(&uid_key) {
                report.conflicts.push(CloudSyncConflict {
                    calendar_id: remote.slug.clone(),
                    uid,
                    remote_id: prev.remote_id,
                    local_etag: prev.etag,
                    remote_etag: resp.header("etag").map(normalize_etag),
                });
            }
            continue;
        }
        if matches!(resp.status, 200..=299 | 404 | 410) {
            col_state.items.remove(&uid_key);
            report.deleted_remote += 1;
            continue;
        }
        return Err(map_http_error(resp.status, &resp.body));
    }
    Ok(())
}

pub(super) fn format_recurrence_lines(event: &CalendarEvent) -> Vec<String> {
    let Some(spec) = &event.recurrence else {
        return Vec::new();
    };
    let zone = event.timing.zone();
    let mut lines = Vec::new();
    if let Some(rule) = &spec.rule {
        lines.push(format!("RRULE:{rule}"));
    }
    for key in &spec.rdates {
        lines.push(format_occurrence_key("RDATE", *key, zone));
    }
    for key in &spec.exdates {
        lines.push(format_occurrence_key("EXDATE", *key, zone));
    }
    lines
}

pub(super) fn parse_recurrence_lines(lines: &[String]) -> Option<RecurrenceSpec> {
    if lines.is_empty() {
        return None;
    }
    let mut spec = RecurrenceSpec::default();
    for raw in lines {
        let trimmed = raw.trim();
        if let Some(rule_str) = trimmed.strip_prefix("RRULE:") {
            if let Ok(rule) = RecurrenceRule::from_str(rule_str) {
                spec.rule = Some(rule);
            }
        } else if let Some((head, val)) = trimmed.split_once(':') {
            let (prop, params) = head.split_once(';').unwrap_or((head, ""));
            let keys = parse_occurrence_keys(val, params);
            if prop.eq_ignore_ascii_case("RDATE") {
                spec.rdates.extend(keys);
            } else if prop.eq_ignore_ascii_case("EXDATE") {
                spec.exdates.extend(keys);
            }
        }
    }
    (spec.rule.is_some() || !spec.rdates.is_empty() || !spec.exdates.is_empty()).then_some(spec)
}

fn format_occurrence_key(name: &str, key: OccurrenceKey, zone: Option<Tz>) -> String {
    match key {
        OccurrenceKey::Date(d) => format!("{name};VALUE=DATE:{}", d.format("%Y%m%d")),
        OccurrenceKey::Floating(dt) => format!("{name}:{}", dt.format("%Y%m%dT%H%M%S")),
        OccurrenceKey::Instant(utc) => match zone {
            Some(tz) if tz != chrono_tz::UTC => {
                let local = utc.with_timezone(&tz);
                format!(
                    "{name};TZID={}:{}",
                    tz.name(),
                    local.format("%Y%m%dT%H%M%S")
                )
            }
            _ => format!("{name}:{}", utc.format("%Y%m%dT%H%M%SZ")),
        },
    }
}

fn parse_occurrence_keys(value: &str, params: &str) -> Vec<OccurrenceKey> {
    let tz_opt: Option<Tz> = params.split(';').find_map(|part| {
        let (k, v) = part.split_once('=')?;
        k.eq_ignore_ascii_case("TZID")
            .then(|| v.trim().trim_matches('"').parse::<Tz>().ok())
            .flatten()
    });
    let mut keys = Vec::new();
    for item in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if item.len() == 8
            && let Ok(date) = NaiveDate::parse_from_str(item, "%Y%m%d")
        {
            keys.push(OccurrenceKey::Date(date));
        } else if let Some(utc_str) = item.strip_suffix('Z')
            && let Ok(dt) = NaiveDateTime::parse_from_str(utc_str, "%Y%m%dT%H%M%S")
        {
            keys.push(OccurrenceKey::Instant(
                DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc),
            ));
        } else if let Ok(naive) = NaiveDateTime::parse_from_str(item, "%Y%m%dT%H%M%S") {
            match tz_opt {
                Some(tz) => {
                    let instant = super::model::resolve_local(tz, naive).with_timezone(&Utc);
                    keys.push(OccurrenceKey::Instant(instant));
                }
                None => keys.push(OccurrenceKey::Floating(naive)),
            }
        }
    }
    keys
}
