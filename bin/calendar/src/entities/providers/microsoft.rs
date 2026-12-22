//! Microsoft 365 Graph calendar client with `calendarView/delta` sync, HTTP `410` recovery,
//! Windows-to-IANA timezone mapping, optimistic `If-Match` mutations, and `RSCALE` fallback.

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
use super::super::recurrence::DateWindow;
use super::super::store::CalendarStore;
use super::super::vdir::VdirRepository;
use super::{
    CloudCollectionState, CloudSyncReport, CloudSyncState, ProviderError, RemoteCloudCalendar,
    apply_remote_event, apply_remote_tombstone, ensure_local_collection, format_recurrence_lines,
    lookup_tracked_uid, map_http_error, normalize_etag, parse_rfc3339_or_naive,
    percent_encode_segment, push_json_changes, snapshot_local_hashes, unique_slug,
};

pub const GRAPH_API_BASE: &str = "https://graph.microsoft.com/v1.0";
const MAX_PAGES: usize = 500;
const FALLBACK_RDATE_EXT_ID: &str =
    "String {00020329-0000-0000-C000-000000000046} Name gds-calendar-rdates";

/// Stateless async Microsoft Graph v1.0 calendar client.
#[derive(Debug, Clone)]
pub struct MicrosoftGraphClient {
    api_base: String,
    tls_config: Option<Arc<rustls::ClientConfig>>,
}

impl Default for MicrosoftGraphClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MicrosoftGraphClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            api_base: GRAPH_API_BASE.to_owned(),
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

    /// Lists calendars via `GET /me/calendars`.
    ///
    /// # Errors
    ///
    /// Fails on transport, auth, HTTP, or JSON parsing errors.
    pub async fn list_calendars(
        &self,
        access_token: &str,
    ) -> Result<Vec<RemoteCloudCalendar>, ProviderError> {
        let url = format!("{}/me/calendars", self.api_base);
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
        let parsed: GraphListResponse<GraphCalendarEntry> = serde_json::from_slice(&resp.body)
            .map_err(|err| ProviderError::Parse(format!("invalid /me/calendars JSON: {err}")))?;
        let mut used = HashSet::new();
        let mut out = Vec::with_capacity(parsed.value.len());
        for item in parsed.value {
            let display_name = item
                .name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| item.id.clone());
            let slug = unique_slug("ms", &display_name, &mut used);
            let color = item
                .hex_color
                .as_deref()
                .and_then(|hex| Rgb::from_str(hex).ok());
            out.push(RemoteCloudCalendar {
                remote_id: item.id,
                slug,
                display_name,
                description: String::new(),
                color,
                read_only: item.can_edit == Some(false),
                is_primary: item.is_default_calendar.unwrap_or(false),
            });
        }
        Ok(out)
    }

    /// Runs a two-way delta sync pass for `remote` within `window`.
    ///
    /// # Errors
    ///
    /// Fails on transport, auth, HTTP, parse, store, or vdir errors. Individual item conflicts are
    /// recorded in [`CloudSyncReport::conflicts`] without aborting the pass.
    pub async fn sync_calendar(
        &self,
        access_token: &str,
        remote: &RemoteCloudCalendar,
        window: DateWindow,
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

        let (items, next_delta) = match self
            .fetch_delta(&auth, &cal_seg, window, col_state.delta_link.as_deref())
            .await
        {
            Ok(ok) => ok,
            Err(ProviderError::Gone) => {
                col_state.delta_link = None;
                self.fetch_delta(&auth, &cal_seg, window, None).await?
            }
            Err(err) => return Err(err),
        };
        if next_delta.is_some() {
            col_state.delta_link = next_delta;
        }

        let mut report = CloudSyncReport::default();
        let mut conflicted_uids = HashSet::new();
        let mut handled_remote_uids = HashSet::new();

        for item in items {
            let etag = item
                .odata_etag
                .as_deref()
                .or(item.change_key.as_deref())
                .map(normalize_etag)
                .unwrap_or_default();
            if item.removed.is_some() {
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
            let Some(ev) = graph_event_to_model(&item, &remote.slug, tracked.as_deref()) else {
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
            let events_base = format!("{}/me/calendars/{cal_seg}/events", self.api_base);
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
                serialize_graph_event,
                parse_saved_graph_event,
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

    async fn fetch_delta(
        &self,
        auth: &HttpAuth,
        cal_seg: &str,
        window: DateWindow,
        delta_link: Option<&str>,
    ) -> Result<(Vec<GraphEvent>, Option<String>), ProviderError> {
        let mut next_url = match delta_link {
            Some(link) => link.to_owned(),
            None => format!(
                "{}/me/calendars/{cal_seg}/calendarView/delta?startDateTime={}T00:00:00Z&endDateTime={}T00:00:00Z",
                self.api_base,
                window.start.format("%Y-%m-%d"),
                window.end_exclusive.format("%Y-%m-%d"),
            ),
        };
        let mut items = Vec::new();
        let mut new_delta_link = None;
        for _ in 0..MAX_PAGES {
            let resp = send_http_request(
                HttpMethod::Get,
                &next_url,
                Some(auth),
                &[
                    ("Accept", "application/json"),
                    ("Prefer", "odata.maxpagesize=100"),
                ],
                &[],
                self.tls_config.as_ref(),
            )
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
            if !(200..300).contains(&resp.status) {
                return Err(map_http_error(resp.status, &resp.body));
            }
            let page: GraphListResponse<GraphEvent> = serde_json::from_slice(&resp.body)
                .map_err(|err| ProviderError::Parse(format!("invalid Graph delta JSON: {err}")))?;
            items.extend(page.value);
            if page.delta_link.is_some() {
                new_delta_link = page.delta_link;
            }
            match page.next_link.filter(|s| !s.is_empty()) {
                Some(link) => next_url = link,
                None => return Ok((items, new_delta_link)),
            }
        }
        Err(ProviderError::Parse(
            "Microsoft Graph delta pagination exceeded limit".to_owned(),
        ))
    }
}

fn serialize_graph_event(ev: &CalendarEvent) -> Result<Vec<u8>, ProviderError> {
    serde_json::to_vec(&model_to_graph_event(ev))
        .map_err(|err| ProviderError::Parse(err.to_string()))
}

fn parse_saved_graph_event(body: &[u8]) -> (Option<String>, Option<String>) {
    serde_json::from_slice::<GraphEvent>(body)
        .ok()
        .map_or((None, None), |g| {
            (Some(g.id), g.odata_etag.or(g.change_key))
        })
}

#[derive(Debug, Deserialize)]
struct GraphListResponse<T> {
    #[serde(default = "Vec::new")]
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    delta_link: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphCalendarEntry {
    id: String,
    name: Option<String>,
    hex_color: Option<String>,
    can_edit: Option<bool>,
    is_default_calendar: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphEvent {
    id: String,
    #[serde(rename = "@odata.etag")]
    odata_etag: Option<String>,
    change_key: Option<String>,
    #[serde(rename = "iCalUId")]
    ical_uid: Option<String>,
    #[serde(rename = "@removed")]
    removed: Option<serde_json::Value>,
    subject: Option<String>,
    body: Option<GraphBody>,
    body_preview: Option<String>,
    location: Option<GraphLocation>,
    is_all_day: Option<bool>,
    is_cancelled: Option<bool>,
    start: Option<GraphDateTimeZone>,
    end: Option<GraphDateTimeZone>,
    online_meeting: Option<GraphOnlineMeeting>,
    #[serde(default)]
    attendees: Vec<GraphAttendee>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphBody {
    content_type: Option<String>,
    content: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphLocation {
    display_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphDateTimeZone {
    date_time: String,
    time_zone: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphOnlineMeeting {
    join_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphAttendee {
    email_address: GraphEmailAddress,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<GraphResponseStatus>,
}

#[derive(Debug, Serialize, Deserialize)]
struct GraphEmailAddress {
    address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct GraphResponseStatus {
    response: Option<String>,
}

#[derive(Debug, Serialize)]
struct GraphExtendedProperty {
    id: &'static str,
    value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutgoingGraphEvent {
    #[serde(rename = "iCalUId")]
    ical_uid: String,
    subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<GraphBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<GraphLocation>,
    is_all_day: bool,
    start: GraphDateTimeZone,
    end: GraphDateTimeZone,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attendees: Vec<GraphAttendee>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    single_value_extended_properties: Vec<GraphExtendedProperty>,
}

fn map_windows_or_iana_tz(raw: Option<&str>) -> Tz {
    let Some(name) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return chrono_tz::UTC;
    };
    match name {
        "UTC" | "GMT" => "UTC",
        "China Standard Time" => "Asia/Shanghai",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Mountain Standard Time" => "America/Denver",
        "Central Standard Time" => "America/Chicago",
        "Eastern Standard Time" => "America/New_York",
        "GMT Standard Time" => "Europe/London",
        "W. Europe Standard Time" | "Central Europe Standard Time" => "Europe/Berlin",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Singapore Standard Time" => "Asia/Singapore",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        other => other,
    }
    .parse::<Tz>()
    .unwrap_or(chrono_tz::UTC)
}

fn graph_event_to_model(
    item: &GraphEvent,
    calendar_id: &CalendarId,
    tracked_uid: Option<&str>,
) -> Option<CalendarEvent> {
    let raw_uid = tracked_uid
        .map(str::to_owned)
        .or_else(|| item.ical_uid.clone().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| format!("{}@graph.microsoft.com", item.id));
    let uid = EventUid::from_str(&raw_uid).ok()?;
    let start_obj = item.start.as_ref()?;
    let timing = if item.is_all_day == Some(true) {
        let s = NaiveDate::parse_from_str(start_obj.date_time.get(..10)?, "%Y-%m-%d").ok()?;
        let e = item
            .end
            .as_ref()
            .and_then(|end| end.date_time.get(..10))
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .filter(|&d| d > s)
            .unwrap_or_else(|| s.succ_opt().unwrap_or(s));
        EventTiming::AllDay {
            start: s,
            end_exclusive: e,
        }
    } else {
        let tz = map_windows_or_iana_tz(start_obj.time_zone.as_deref());
        let s_dt = parse_rfc3339_or_naive(&start_obj.date_time, tz)?;
        let e_dt = item
            .end
            .as_ref()
            .and_then(|end| {
                let end_tz = map_windows_or_iana_tz(end.time_zone.as_deref());
                parse_rfc3339_or_naive(&end.date_time, end_tz)
            })
            .filter(|&e| e > s_dt)
            .unwrap_or_else(|| s_dt + Duration::hours(1));
        EventTiming::Zoned {
            start: s_dt,
            end: e_dt,
            tzid: tz.name().to_owned(),
        }
    };
    let mut ev = CalendarEvent::new(
        uid,
        calendar_id.clone(),
        item.subject.as_deref().unwrap_or("(No title)"),
        timing,
    );
    ev.description = item
        .body
        .as_ref()
        .and_then(|b| b.content.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| item.body_preview.clone())
        .unwrap_or_default();
    ev.location = item
        .location
        .as_ref()
        .and_then(|l| l.display_name.clone())
        .unwrap_or_default();
    ev.conference_url = item
        .online_meeting
        .as_ref()
        .and_then(|m| m.join_url.clone());
    ev.status = if item.is_cancelled == Some(true) {
        EventStatus::Cancelled
    } else {
        EventStatus::Confirmed
    };
    ev.attendees = item
        .attendees
        .iter()
        .map(|a| Participant {
            address: a.email_address.address.clone(),
            common_name: a.email_address.name.clone(),
            partstat: match a.status.as_ref().and_then(|s| s.response.as_deref()) {
                Some("accepted") => PartStat::Accepted,
                Some("tentativelyAccepted") => PartStat::Tentative,
                Some("declined") => PartStat::Declined,
                _ => PartStat::NeedsAction,
            },
            ..Participant::new(a.email_address.address.clone())
        })
        .collect();
    Some(ev)
}

fn model_to_graph_event(ev: &CalendarEvent) -> OutgoingGraphEvent {
    let dtz = |date_time: String, zone: String| GraphDateTimeZone {
        date_time,
        time_zone: Some(zone),
    };
    let (is_all_day, start, end) = match &ev.timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => (
            true,
            dtz(
                format!("{}T00:00:00", start.format("%Y-%m-%d")),
                "UTC".to_owned(),
            ),
            dtz(
                format!("{}T00:00:00", end_exclusive.format("%Y-%m-%d")),
                "UTC".to_owned(),
            ),
        ),
        EventTiming::Floating { start, end } => (
            false,
            dtz(
                start.format("%Y-%m-%dT%H:%M:%S").to_string(),
                "UTC".to_owned(),
            ),
            dtz(
                end.format("%Y-%m-%dT%H:%M:%S").to_string(),
                "UTC".to_owned(),
            ),
        ),
        EventTiming::Zoned { start, end, tzid } => {
            let zone = if tzid.is_empty() {
                "UTC".to_owned()
            } else {
                tzid.clone()
            };
            (
                false,
                dtz(start.format("%Y-%m-%dT%H:%M:%S").to_string(), zone.clone()),
                dtz(end.format("%Y-%m-%dT%H:%M:%S").to_string(), zone),
            )
        }
    };
    let rlines = format_recurrence_lines(ev);
    let single_value_extended_properties = if rlines.is_empty() {
        Vec::new()
    } else {
        vec![GraphExtendedProperty {
            id: FALLBACK_RDATE_EXT_ID,
            value: rlines.join("\n"),
        }]
    };
    let attendees = ev
        .attendees
        .iter()
        .map(|p| GraphAttendee {
            email_address: GraphEmailAddress {
                address: p.address.clone(),
                name: p.common_name.clone(),
            },
            status: Some(GraphResponseStatus {
                response: Some(
                    match p.partstat {
                        PartStat::Accepted => "accepted",
                        PartStat::Tentative => "tentativelyAccepted",
                        PartStat::Declined => "declined",
                        PartStat::NeedsAction => "notResponded",
                    }
                    .to_owned(),
                ),
            }),
        })
        .collect();
    OutgoingGraphEvent {
        ical_uid: ev.uid.as_str().to_owned(),
        subject: ev.summary.clone(),
        body: (!ev.description.is_empty()).then(|| GraphBody {
            content_type: Some("text".to_owned()),
            content: Some(ev.description.clone()),
        }),
        location: (!ev.location.is_empty()).then(|| GraphLocation {
            display_name: Some(ev.location.clone()),
        }),
        is_all_day,
        start,
        end,
        attendees,
        single_value_extended_properties,
    }
}
