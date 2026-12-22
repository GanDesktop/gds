//! Google Calendar API v3 client with incremental `syncToken` pull, HTTP `410` recovery,
//! optimistic `If-Match` updates/deletions, and RFC 7529 `RSCALE` -> `RDATE` cloud fallback.

use std::collections::HashSet;
use std::str::FromStr;
use std::sync::Arc;

use chrono::{Duration, NaiveDate};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use super::super::caldav::{HttpAuth, HttpMethod, send_http_request};
use super::super::model::{
    CalendarEvent, CalendarId, EventStatus, EventTiming, EventUid, PartStat, Participant, Rgb,
};
use super::super::store::CalendarStore;
use super::super::vdir::VdirRepository;
use super::{
    CloudCollectionState, CloudSyncReport, CloudSyncState, ProviderError, RemoteCloudCalendar,
    apply_remote_event, apply_remote_tombstone, ensure_local_collection, format_recurrence_lines,
    lookup_tracked_uid, map_http_error, normalize_etag, parse_recurrence_lines,
    parse_rfc3339_or_naive, percent_encode_query, percent_encode_segment, push_json_changes,
    snapshot_local_hashes, unique_slug,
};

pub const GOOGLE_API_BASE: &str = "https://www.googleapis.com/calendar/v3";
const MAX_PAGES: usize = 500;

/// Stateless async Google Calendar API v3 client.
#[derive(Debug, Clone)]
pub struct GoogleCalendarClient {
    api_base: String,
    tls_config: Option<Arc<rustls::ClientConfig>>,
}

impl Default for GoogleCalendarClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GoogleCalendarClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            api_base: GOOGLE_API_BASE.to_owned(),
            tls_config: None,
        }
    }

    #[must_use]
    pub fn with_base_and_tls(
        api_base: impl Into<String>,
        tls_config: Option<Arc<rustls::ClientConfig>>,
    ) -> Self {
        Self {
            api_base: api_base.into().trim_end_matches('/').to_owned(),
            tls_config,
        }
    }

    /// Lists calendars via `GET /users/me/calendarList`.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP/auth, or JSON parsing errors.
    pub async fn list_calendars(
        &self,
        access_token: &str,
    ) -> Result<Vec<RemoteCloudCalendar>, ProviderError> {
        let url = format!("{}/users/me/calendarList", self.api_base);
        let auth = HttpAuth::Bearer(access_token.to_owned());
        let resp = send_http_request(
            HttpMethod::Get,
            &url,
            Some(&auth),
            &[("Accept", "application/json")],
            &[],
            self.tls_config.as_ref(),
        )
        .await
        .map_err(|err| ProviderError::Transport(err.to_string()))?;
        if !(200..300).contains(&resp.status) {
            return Err(map_http_error(resp.status, &resp.body));
        }
        let parsed: GoogleCalendarListResponse = serde_json::from_slice(&resp.body)
            .map_err(|err| ProviderError::Parse(format!("invalid calendarList JSON: {err}")))?;
        let mut used = HashSet::new();
        let mut out = Vec::with_capacity(parsed.items.len());
        for item in parsed.items {
            let display_name = item
                .summary
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| item.id.clone());
            let slug = unique_slug("google", &display_name, &mut used);
            let read_only = matches!(
                item.access_role.as_deref(),
                Some("reader" | "freeBusyReader")
            );
            let color = item
                .background_color
                .as_deref()
                .and_then(|hex| Rgb::from_str(hex).ok());
            out.push(RemoteCloudCalendar {
                remote_id: item.id,
                slug,
                display_name,
                description: item.description.unwrap_or_default(),
                color,
                read_only,
                is_primary: item.primary.unwrap_or(false),
            });
        }
        Ok(out)
    }

    /// Runs a two-way incremental sync pass for `remote` against `store` and optional `vdir`.
    ///
    /// # Errors
    ///
    /// Fails on transport, auth, HTTP, parse, store, or vdir errors. Individual item conflicts are
    /// recorded in [`CloudSyncReport::conflicts`] without aborting the pass.
    pub async fn sync_calendar(
        &self,
        access_token: &str,
        remote: &RemoteCloudCalendar,
        store: &mut CalendarStore,
        mut vdir: Option<&mut VdirRepository>,
        state: &mut CloudSyncState,
    ) -> Result<CloudSyncReport, ProviderError> {
        ensure_local_collection(remote, store, vdir.as_deref_mut())?;
        let col_state = state
            .collections
            .entry(remote.slug.as_str().to_owned())
            .or_insert_with(|| CloudCollectionState {
                remote_id: remote.remote_id.clone(),
                ..CloudCollectionState::default()
            });
        col_state.remote_id = remote.remote_id.clone();

        let (local_uids, local_hashes) = snapshot_local_hashes(store, &remote.slug);
        let auth = HttpAuth::Bearer(access_token.to_owned());
        let cal_seg = percent_encode_segment(&remote.remote_id);

        let (pulled_items, next_sync_token) = match self
            .fetch_all_events(&auth, &cal_seg, col_state.sync_token.as_deref())
            .await
        {
            Ok(ok) => ok,
            Err(ProviderError::Gone) => {
                col_state.sync_token = None;
                self.fetch_all_events(&auth, &cal_seg, None).await?
            }
            Err(err) => return Err(err),
        };
        if next_sync_token.is_some() {
            col_state.sync_token = next_sync_token;
        }

        let mut report = CloudSyncReport::default();
        let mut conflicted_uids = HashSet::new();
        let mut handled_remote_uids = HashSet::new();

        for item in pulled_items {
            let etag = item.etag.as_deref().map(normalize_etag).unwrap_or_default();
            if item.status.as_deref() == Some("cancelled") {
                if let Some(uid_key) =
                    lookup_tracked_uid(col_state, &local_hashes, item.ical_uid.as_deref(), &item.id)
                {
                    apply_remote_tombstone(
                        &remote.slug,
                        &uid_key,
                        &item.id,
                        col_state,
                        &local_hashes,
                        store,
                        &mut report,
                        &mut conflicted_uids,
                        &mut handled_remote_uids,
                    )?;
                }
                continue;
            }
            let tracked =
                lookup_tracked_uid(col_state, &local_hashes, item.ical_uid.as_deref(), &item.id);
            let Some(ev) = google_event_to_model(&item, &remote.slug, tracked.as_deref()) else {
                continue;
            };
            apply_remote_event(
                &remote.slug,
                ev,
                item.id,
                etag,
                col_state,
                &local_hashes,
                store,
                &mut report,
                &mut conflicted_uids,
                &mut handled_remote_uids,
            )?;
        }

        if !remote.read_only {
            let events_base = format!("{}/calendars/{cal_seg}/events", self.api_base);
            push_json_changes(
                &auth,
                &events_base,
                self.tls_config.as_ref(),
                remote,
                store,
                col_state,
                &local_uids,
                &local_hashes,
                &handled_remote_uids,
                &conflicted_uids,
                &mut report,
                serialize_google_event,
                parse_saved_google_event,
            )
            .await?;
        }

        if let Some(repo) = vdir
            && !report.changes.is_empty()
        {
            repo.persist(store, &report.changes)?;
        }
        Ok(report)
    }

    async fn fetch_all_events(
        &self,
        auth: &HttpAuth,
        cal_seg: &str,
        sync_token: Option<&str>,
    ) -> Result<(Vec<GoogleEvent>, Option<String>), ProviderError> {
        let mut items = Vec::new();
        let mut page_token: Option<String> = None;
        let mut next_sync_token = None;
        for _ in 0..MAX_PAGES {
            let mut url = format!("{}/calendars/{cal_seg}/events?", self.api_base);
            if let Some(tok) = sync_token {
                url.push_str("syncToken=");
                url.push_str(&percent_encode_query(tok));
            } else {
                url.push_str("singleEvents=false");
            }
            if let Some(page) = &page_token {
                url.push_str("&pageToken=");
                url.push_str(&percent_encode_query(page));
            }
            let resp = send_http_request(
                HttpMethod::Get,
                &url,
                Some(auth),
                &[("Accept", "application/json")],
                &[],
                self.tls_config.as_ref(),
            )
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
            if !(200..300).contains(&resp.status) {
                return Err(map_http_error(resp.status, &resp.body));
            }
            let page: GoogleEventListResponse = serde_json::from_slice(&resp.body)
                .map_err(|err| ProviderError::Parse(format!("invalid events JSON: {err}")))?;
            items.extend(page.items);
            if page.next_sync_token.is_some() {
                next_sync_token = page.next_sync_token;
            }
            match page.next_page_token.filter(|s| !s.is_empty()) {
                Some(tok) => page_token = Some(tok),
                None => return Ok((items, next_sync_token)),
            }
        }
        Err(ProviderError::Parse(
            "Google events pagination exceeded limit".to_owned(),
        ))
    }
}

fn serialize_google_event(ev: &CalendarEvent) -> Result<Vec<u8>, ProviderError> {
    serde_json::to_vec(&model_to_google_event(ev))
        .map_err(|err| ProviderError::Parse(err.to_string()))
}

fn parse_saved_google_event(body: &[u8]) -> (Option<String>, Option<String>) {
    serde_json::from_slice::<GoogleEvent>(body)
        .ok()
        .map_or((None, None), |g| (Some(g.id), g.etag))
}

#[derive(Debug, Deserialize)]
struct GoogleCalendarListResponse {
    #[serde(default)]
    items: Vec<GoogleCalendarListEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleCalendarListEntry {
    id: String,
    summary: Option<String>,
    description: Option<String>,
    background_color: Option<String>,
    access_role: Option<String>,
    primary: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleEventListResponse {
    #[serde(default)]
    items: Vec<GoogleEvent>,
    next_page_token: Option<String>,
    next_sync_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleEvent {
    id: String,
    etag: Option<String>,
    #[serde(rename = "iCalUID")]
    ical_uid: Option<String>,
    status: Option<String>,
    summary: Option<String>,
    description: Option<String>,
    location: Option<String>,
    start: Option<GoogleEventTime>,
    end: Option<GoogleEventTime>,
    #[serde(default)]
    recurrence: Vec<String>,
    hangout_link: Option<String>,
    conference_data: Option<GoogleConferenceData>,
    #[serde(default)]
    attendees: Vec<GoogleAttendee>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleConferenceData {
    #[serde(default)]
    entry_points: Vec<GoogleEntryPoint>,
}

#[derive(Debug, Deserialize)]
struct GoogleEntryPoint {
    uri: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleEventTime {
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_zone: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleAttendee {
    email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_status: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutgoingGoogleEvent {
    #[serde(rename = "iCalUID")]
    ical_uid: String,
    summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    location: String,
    status: &'static str,
    start: GoogleEventTime,
    end: GoogleEventTime,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recurrence: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attendees: Vec<GoogleAttendee>,
}

fn google_event_to_model(
    item: &GoogleEvent,
    calendar_id: &CalendarId,
    tracked_uid: Option<&str>,
) -> Option<CalendarEvent> {
    let raw_uid = tracked_uid
        .map(str::to_owned)
        .or_else(|| item.ical_uid.clone().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| format!("{}@google.com", item.id));
    let uid = EventUid::from_str(&raw_uid).ok()?;
    let timing = parse_google_timing(item.start.as_ref()?, item.end.as_ref())?;
    let mut ev = CalendarEvent::new(
        uid,
        calendar_id.clone(),
        item.summary.as_deref().unwrap_or("(No title)"),
        timing,
    );
    ev.description = item.description.clone().unwrap_or_default();
    ev.location = item.location.clone().unwrap_or_default();
    ev.status = match item.status.as_deref() {
        Some("tentative") => EventStatus::Tentative,
        Some("cancelled") => EventStatus::Cancelled,
        _ => EventStatus::Confirmed,
    };
    ev.recurrence = parse_recurrence_lines(&item.recurrence);
    ev.conference_url = item.hangout_link.clone().or_else(|| {
        item.conference_data
            .as_ref()
            .and_then(|d| d.entry_points.iter().find_map(|ep| ep.uri.clone()))
    });
    ev.attendees = item
        .attendees
        .iter()
        .map(|a| Participant {
            address: a.email.clone(),
            common_name: a.display_name.clone(),
            partstat: match a.response_status.as_deref() {
                Some("accepted") => PartStat::Accepted,
                Some("tentative") => PartStat::Tentative,
                Some("declined") => PartStat::Declined,
                _ => PartStat::NeedsAction,
            },
            ..Participant::new(a.email.clone())
        })
        .collect();
    Some(ev)
}

fn parse_google_timing(
    start: &GoogleEventTime,
    end: Option<&GoogleEventTime>,
) -> Option<EventTiming> {
    if let Some(date_str) = start.date.as_deref() {
        let s = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
        let e = end
            .and_then(|t| t.date.as_deref())
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .filter(|&d| d > s)
            .unwrap_or_else(|| s.succ_opt().unwrap_or(s));
        return Some(EventTiming::AllDay {
            start: s,
            end_exclusive: e,
        });
    }
    let tz: Tz = start
        .time_zone
        .as_deref()
        .and_then(|name| name.parse().ok())
        .unwrap_or(chrono_tz::UTC);
    let s_dt = parse_rfc3339_or_naive(start.date_time.as_deref()?, tz)?;
    let e_dt = end
        .and_then(|t| t.date_time.as_deref())
        .and_then(|raw| parse_rfc3339_or_naive(raw, tz))
        .filter(|&e| e > s_dt)
        .unwrap_or_else(|| s_dt + Duration::hours(1));
    let tzid = start
        .time_zone
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "UTC".to_owned());
    Some(EventTiming::Zoned {
        start: s_dt,
        end: e_dt,
        tzid,
    })
}

fn model_to_google_event(ev: &CalendarEvent) -> OutgoingGoogleEvent {
    let time = |date: Option<String>, date_time: Option<String>, time_zone: Option<String>| {
        GoogleEventTime {
            date,
            date_time,
            time_zone,
        }
    };
    let (start, end) = match &ev.timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => (
            time(Some(start.format("%Y-%m-%d").to_string()), None, None),
            time(
                Some(end_exclusive.format("%Y-%m-%d").to_string()),
                None,
                None,
            ),
        ),
        EventTiming::Floating { start, end } => (
            time(
                None,
                Some(start.and_utc().to_rfc3339()),
                Some("UTC".to_owned()),
            ),
            time(
                None,
                Some(end.and_utc().to_rfc3339()),
                Some("UTC".to_owned()),
            ),
        ),
        EventTiming::Zoned { start, end, tzid } => {
            let zone = if tzid.is_empty() {
                "UTC".to_owned()
            } else {
                tzid.clone()
            };
            (
                time(None, Some(start.to_rfc3339()), Some(zone.clone())),
                time(None, Some(end.to_rfc3339()), Some(zone)),
            )
        }
    };
    let attendees = ev
        .attendees
        .iter()
        .map(|p| GoogleAttendee {
            email: p.address.clone(),
            display_name: p.common_name.clone(),
            response_status: Some(
                match p.partstat {
                    PartStat::Accepted => "accepted",
                    PartStat::Tentative => "tentative",
                    PartStat::Declined => "declined",
                    PartStat::NeedsAction => "needsAction",
                }
                .to_owned(),
            ),
        })
        .collect();
    OutgoingGoogleEvent {
        ical_uid: ev.uid.as_str().to_owned(),
        summary: ev.summary.clone(),
        description: ev.description.clone(),
        location: ev.location.clone(),
        status: match ev.status {
            EventStatus::Confirmed => "confirmed",
            EventStatus::Tentative => "tentative",
            EventStatus::Cancelled => "cancelled",
        },
        start,
        end,
        recurrence: format_recurrence_lines(ev),
        attendees,
    }
}
