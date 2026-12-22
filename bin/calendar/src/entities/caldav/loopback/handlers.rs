//! HTTP/WebDAV/CalDAV request handlers and default `webcal://` feed for [`super::LoopbackCalDavServer`].

use super::super::super::ics::IcsDocument;
use super::super::super::model::{
    CalendarCollection, CalendarColor, CalendarEvent, CalendarId, EventTiming, EventUid,
    ItipMethod, PaletteRole,
};
use super::super::super::recurrence::{DateWindow, EventOccurrence};
use super::super::http::{HttpMethod, IncomingRequest};
use super::super::xml::{
    NS_APPLE, NS_CALDAV, NS_CS, NS_DAV, ReportRequest, escape_xml, normalize_etag,
    parse_mkcalendar_request, parse_report_request,
};
use super::{
    CALENDAR_HOME_HREF, DAV_ROOT, PRINCIPAL_HREF, ServerCollection, ServerState, StoredEntry,
    WEBCAL_FEED_PATH, compute_etag,
};
use chrono::NaiveDate;
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

pub(super) fn handle_request(
    state: &Arc<Mutex<ServerState>>,
    req: &IncomingRequest,
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let path = req.target.split('?').next().unwrap_or(req.target.as_str());

    if req.method == HttpMethod::Options {
        return (
            200,
            "OK",
            vec![
                ("DAV", "1, 2, calendar-access, sync-collection".to_owned()),
                (
                    "Allow",
                    "OPTIONS, GET, PUT, DELETE, PROPFIND, REPORT, MKCALENDAR".to_owned(),
                ),
            ],
            Vec::new(),
        );
    }

    if path == "/.well-known/caldav" {
        return (
            301,
            "Moved Permanently",
            vec![("Location", DAV_ROOT.to_owned())],
            Vec::new(),
        );
    }

    if path == WEBCAL_FEED_PATH && req.method == HttpMethod::Get {
        let body = state
            .lock()
            .map(|g| g.webcal_ics.as_bytes().to_vec())
            .unwrap_or_default();
        return (
            200,
            "OK",
            vec![("Content-Type", "text/calendar; charset=utf-8".to_owned())],
            body,
        );
    }

    if (path == DAV_ROOT || path == "/dav") && req.method == HttpMethod::Propfind {
        let xml = format!(
            concat!(
                r#"<?xml version="1.0" encoding="utf-8"?>"#,
                r#"<d:multistatus xmlns:d="{dav}">"#,
                r#"<d:response><d:href>{root}</d:href><d:propstat><d:prop>"#,
                r#"<d:current-user-principal><d:href>{principal}</d:href></d:current-user-principal>"#,
                r#"</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                r#"</d:multistatus>"#,
            ),
            dav = NS_DAV,
            root = DAV_ROOT,
            principal = PRINCIPAL_HREF,
        );
        return multistatus_response(xml);
    }

    if (path == PRINCIPAL_HREF || path == PRINCIPAL_HREF.trim_end_matches('/'))
        && req.method == HttpMethod::Propfind
    {
        let xml = format!(
            concat!(
                r#"<?xml version="1.0" encoding="utf-8"?>"#,
                r#"<d:multistatus xmlns:d="{dav}" xmlns:c="{caldav}">"#,
                r#"<d:response><d:href>{principal}</d:href><d:propstat><d:prop>"#,
                r#"<c:calendar-home-set><d:href>{home}</d:href></c:calendar-home-set>"#,
                r#"</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                r#"</d:multistatus>"#,
            ),
            dav = NS_DAV,
            caldav = NS_CALDAV,
            principal = PRINCIPAL_HREF,
            home = CALENDAR_HOME_HREF,
        );
        return multistatus_response(xml);
    }

    if (path == CALENDAR_HOME_HREF || path == CALENDAR_HOME_HREF.trim_end_matches('/'))
        && req.method == HttpMethod::Propfind
    {
        let Ok(guard) = state.lock() else {
            return plain_error(500, "Internal Server Error", "state lock poisoned");
        };
        let mut xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="{NS_DAV}" xmlns:c="{NS_CALDAV}" xmlns:a="{NS_APPLE}" xmlns:cs="{NS_CS}">"#,
        );
        xml.push_str(&format!(
            r#"<d:response><d:href>{CALENDAR_HOME_HREF}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
        ));
        for (slug, col) in &guard.collections {
            let href = format!("{CALENDAR_HOME_HREF}{slug}/");
            xml.push_str(&format!(
                concat!(
                    r#"<d:response><d:href>{}</d:href><d:propstat><d:prop>"#,
                    r#"<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>"#,
                    r#"<d:displayname>{}</d:displayname>"#,
                    r#"<c:calendar-description>{}</c:calendar-description>"#,
                    r#"<a:calendar-color>{}</a:calendar-color>"#,
                    r#"<cs:getctag>{}</cs:getctag>"#,
                    r#"<d:sync-token>{}</d:sync-token>"#,
                    r#"<c:supported-calendar-component-set><c:comp name="VEVENT"/><c:comp name="VTODO"/></c:supported-calendar-component-set>"#,
                    r#"</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                ),
                escape_xml(&href),
                escape_xml(&col.meta.display_name),
                escape_xml(&col.meta.description),
                escape_xml(&col.meta.color.hex.to_string()),
                escape_xml(&col.ctag()),
                escape_xml(&col.sync_token()),
            ));
        }
        xml.push_str("</d:multistatus>");
        return multistatus_response(xml);
    }

    // Collection or item routes beneath `/dav/calendars/atlas/<slug>/...`
    let Some(rest) = path.strip_prefix(CALENDAR_HOME_HREF) else {
        return plain_error(404, "Not Found", "unknown path");
    };
    let (slug, item_part) = match rest.split_once('/') {
        Some((s, tail)) => (s, tail),
        None => (rest, ""),
    };
    if slug.is_empty() {
        return plain_error(404, "Not Found", "missing collection slug");
    }

    if item_part.is_empty() {
        return match req.method {
            HttpMethod::Report => handle_report(state, slug, &req.body),
            HttpMethod::Propfind => handle_collection_propfind(state, slug),
            HttpMethod::Mkcalendar => handle_mkcalendar(state, slug, &req.body),
            _ => plain_error(
                405,
                "Method Not Allowed",
                "method not allowed on collection",
            ),
        };
    }

    let full_href = format!("{CALENDAR_HOME_HREF}{slug}/{item_part}");
    match req.method {
        HttpMethod::Get => handle_item_get(state, slug, &full_href),
        HttpMethod::Put => handle_item_put(state, slug, &full_href, req),
        HttpMethod::Delete => handle_item_delete(state, slug, &full_href, req),
        _ => plain_error(
            405,
            "Method Not Allowed",
            "method not allowed on calendar resource",
        ),
    }
}

fn handle_mkcalendar(
    state: &Arc<Mutex<ServerState>>,
    slug: &str,
    body: &[u8],
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let Ok(cal_id) = CalendarId::from_str(slug) else {
        return plain_error(400, "Bad Request", "invalid collection slug");
    };
    let Ok(xml_str) = std::str::from_utf8(body) else {
        return plain_error(400, "Bad Request", "invalid UTF-8 MKCALENDAR body");
    };
    let parsed = match parse_mkcalendar_request(xml_str) {
        Ok(req) => req,
        Err(e) => return plain_error(400, "Bad Request", &e.to_string()),
    };
    let Ok(mut guard) = state.lock() else {
        return plain_error(500, "Internal Server Error", "state lock poisoned");
    };
    if guard.collections.contains_key(slug) {
        return plain_error(405, "Method Not Allowed", "collection already exists");
    }
    let display_name = parsed
        .display_name
        .unwrap_or_else(|| cal_id.as_str().to_owned());
    let color = parsed.color.map_or_else(
        || CalendarColor::from(PaletteRole::Blue),
        CalendarColor::from,
    );
    let mut meta = CalendarCollection::local(cal_id, display_name, color);
    if let Some(desc) = parsed.description {
        meta.description = desc;
    }
    guard.collections.insert(
        slug.to_owned(),
        ServerCollection {
            meta,
            rev: 1,
            entries: BTreeMap::new(),
        },
    );
    (201, "Created", Vec::new(), Vec::new())
}

fn handle_collection_propfind(
    state: &Arc<Mutex<ServerState>>,
    slug: &str,
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let Ok(guard) = state.lock() else {
        return plain_error(500, "Internal Server Error", "state lock poisoned");
    };
    let Some(col) = guard.collections.get(slug) else {
        return plain_error(404, "Not Found", "unknown collection");
    };
    let href = format!("{CALENDAR_HOME_HREF}{slug}/");
    let xml = format!(
        concat!(
            r#"<?xml version="1.0" encoding="utf-8"?>"#,
            r#"<d:multistatus xmlns:d="{dav}" xmlns:c="{caldav}" xmlns:a="{apple}" xmlns:cs="{cs}">"#,
            r#"<d:response><d:href>{href}</d:href><d:propstat><d:prop>"#,
            r#"<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>"#,
            r#"<d:displayname>{name}</d:displayname>"#,
            r#"<cs:getctag>{ctag}</cs:getctag>"#,
            r#"<d:sync-token>{token}</d:sync-token>"#,
            r#"<c:supported-calendar-component-set><c:comp name="VEVENT"/><c:comp name="VTODO"/></c:supported-calendar-component-set>"#,
            r#"</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
            r#"</d:multistatus>"#,
        ),
        dav = NS_DAV,
        caldav = NS_CALDAV,
        apple = NS_APPLE,
        cs = NS_CS,
        href = escape_xml(&href),
        name = escape_xml(&col.meta.display_name),
        ctag = escape_xml(&col.ctag()),
        token = escape_xml(&col.sync_token()),
    );
    multistatus_response(xml)
}

fn handle_report(
    state: &Arc<Mutex<ServerState>>,
    slug: &str,
    body: &[u8],
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let Ok(xml_str) = std::str::from_utf8(body) else {
        return plain_error(400, "Bad Request", "invalid UTF-8 XML");
    };
    let report = match parse_report_request(xml_str) {
        Ok(r) => r,
        Err(e) => return plain_error(400, "Bad Request", &e.to_string()),
    };
    let Ok(guard) = state.lock() else {
        return plain_error(500, "Internal Server Error", "state lock poisoned");
    };
    let Some(col) = guard.collections.get(slug) else {
        return plain_error(404, "Not Found", "unknown collection");
    };

    match report {
        ReportRequest::SyncCollection { sync_token } => {
            let since_rev = match sync_token {
                None => None,
                Some(ref raw) => match col.parse_token(raw) {
                    Some(rev) => Some(rev),
                    None => {
                        let err_xml = format!(
                            r#"<?xml version="1.0" encoding="utf-8"?><d:error xmlns:d="{NS_DAV}"><d:valid-sync-token/></d:error>"#
                        );
                        return (
                            403,
                            "Forbidden",
                            vec![("Content-Type", "application/xml; charset=utf-8".to_owned())],
                            err_xml.into_bytes(),
                        );
                    }
                },
            };

            let mut xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="{NS_DAV}">"#
            );
            for (href, entry) in &col.entries {
                match (since_rev, entry) {
                    (None, StoredEntry::Alive { etag, .. }) => {
                        xml.push_str(&format!(
                            r#"<d:response><d:href>{}</d:href><d:propstat><d:prop><d:getetag>&quot;{}&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                            escape_xml(href),
                            escape_xml(etag),
                        ));
                    }
                    (Some(since), StoredEntry::Alive { etag, rev, .. }) if *rev > since => {
                        xml.push_str(&format!(
                            r#"<d:response><d:href>{}</d:href><d:propstat><d:prop><d:getetag>&quot;{}&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                            escape_xml(href),
                            escape_xml(etag),
                        ));
                    }
                    (Some(since), StoredEntry::Deleted { rev }) if *rev > since => {
                        xml.push_str(&format!(
                            r#"<d:response><d:href>{}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"#,
                            escape_xml(href),
                        ));
                    }
                    _ => {}
                }
            }
            xml.push_str(&format!(
                r#"<d:sync-token>{}</d:sync-token></d:multistatus>"#,
                escape_xml(&col.sync_token()),
            ));
            multistatus_response(xml)
        }
        ReportRequest::CalendarMultiget { hrefs } => {
            let mut xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="{NS_DAV}" xmlns:c="{NS_CALDAV}">"#
            );
            for href in hrefs {
                match col.entries.get(&href) {
                    Some(StoredEntry::Alive { ics, etag, .. }) => {
                        xml.push_str(&format!(
                            r#"<d:response><d:href>{}</d:href><d:propstat><d:prop><d:getetag>&quot;{}&quot;</d:getetag><c:calendar-data>{}</c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                            escape_xml(&href),
                            escape_xml(etag),
                            escape_xml(ics),
                        ));
                    }
                    _ => {
                        xml.push_str(&format!(
                            r#"<d:response><d:href>{}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"#,
                            escape_xml(&href),
                        ));
                    }
                }
            }
            xml.push_str("</d:multistatus>");
            multistatus_response(xml)
        }
        ReportRequest::CalendarQuery {
            start,
            end,
            component,
        } => {
            let cal_id = col.meta.id.clone();
            let mut xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="{NS_DAV}" xmlns:c="{NS_CALDAV}">"#
            );
            for (href, entry) in &col.entries {
                let StoredEntry::Alive { ics, etag, .. } = entry else {
                    continue;
                };
                let is_todo = ics
                    .lines()
                    .any(|line| line.trim().eq_ignore_ascii_case("BEGIN:VTODO"));
                match component.as_deref() {
                    Some("VTODO") if !is_todo => continue,
                    Some("VEVENT") if is_todo => continue,
                    _ => {}
                }
                if !is_todo
                    && let (Some(s), Some(e)) = (start, end)
                    && let Ok(doc) = IcsDocument::parse(ics.as_bytes(), &cal_id)
                {
                    let arcs: Vec<_> = doc.events.into_iter().map(Arc::new).collect();
                    let win = DateWindow::new(
                        s.date_naive(),
                        e.date_naive().succ_opt().unwrap_or(e.date_naive()),
                    );
                    let occs = EventOccurrence::expand(&arcs, win, chrono_tz::UTC);
                    let overlaps = occs.iter().any(|o| {
                        o.span.start_utc(chrono_tz::UTC) < e && o.span.end_utc(chrono_tz::UTC) > s
                    });
                    if !overlaps {
                        continue;
                    }
                }
                xml.push_str(&format!(
                    r#"<d:response><d:href>{}</d:href><d:propstat><d:prop><d:getetag>&quot;{}&quot;</d:getetag><c:calendar-data>{}</c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                    escape_xml(href),
                    escape_xml(etag),
                    escape_xml(ics),
                ));
            }
            xml.push_str("</d:multistatus>");
            multistatus_response(xml)
        }
    }
}

fn handle_item_get(
    state: &Arc<Mutex<ServerState>>,
    slug: &str,
    href: &str,
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let Ok(guard) = state.lock() else {
        return plain_error(500, "Internal Server Error", "state lock poisoned");
    };
    let Some(StoredEntry::Alive { ics, etag, .. }) = guard
        .collections
        .get(slug)
        .and_then(|c| c.entries.get(href))
    else {
        return plain_error(404, "Not Found", "resource not found");
    };
    (
        200,
        "OK",
        vec![
            ("Content-Type", "text/calendar; charset=utf-8".to_owned()),
            ("ETag", format!("\"{etag}\"")),
        ],
        ics.as_bytes().to_vec(),
    )
}

fn handle_item_put(
    state: &Arc<Mutex<ServerState>>,
    slug: &str,
    href: &str,
    req: &IncomingRequest,
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let Ok(ics) = std::str::from_utf8(&req.body) else {
        return plain_error(400, "Bad Request", "invalid UTF-8 calendar payload");
    };
    let Ok(mut guard) = state.lock() else {
        return plain_error(500, "Internal Server Error", "state lock poisoned");
    };
    let Some(col) = guard.collections.get_mut(slug) else {
        return plain_error(404, "Not Found", "unknown collection");
    };

    let current_etag = match col.entries.get(href) {
        Some(StoredEntry::Alive { etag, .. }) => Some(etag.clone()),
        _ => None,
    };

    if req.header("if-none-match").is_some_and(|v| v.trim() == "*")
        && let Some(cur) = current_etag
    {
        return (
            412,
            "Precondition Failed",
            vec![("ETag", format!("\"{cur}\""))],
            b"resource already exists".to_vec(),
        );
    }

    if let Some(expected_raw) = req.header("if-match") {
        let expected = normalize_etag(expected_raw);
        if expected != "*" && current_etag.as_deref() != Some(expected.as_str()) {
            let mut headers = Vec::new();
            if let Some(cur) = current_etag {
                headers.push(("ETag", format!("\"{cur}\"")));
            }
            return (
                412,
                "Precondition Failed",
                headers,
                b"ETag mismatch".to_vec(),
            );
        }
    }

    let existed = current_etag.is_some();
    col.rev = col.rev.saturating_add(1);
    let new_etag = compute_etag(ics, col.rev);
    col.entries.insert(
        href.to_owned(),
        StoredEntry::Alive {
            ics: ics.to_owned(),
            etag: new_etag.clone(),
            rev: col.rev,
        },
    );

    if existed {
        (
            204,
            "No Content",
            vec![("ETag", format!("\"{new_etag}\""))],
            Vec::new(),
        )
    } else {
        (
            201,
            "Created",
            vec![("ETag", format!("\"{new_etag}\""))],
            Vec::new(),
        )
    }
}

fn handle_item_delete(
    state: &Arc<Mutex<ServerState>>,
    slug: &str,
    href: &str,
    req: &IncomingRequest,
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    let Ok(mut guard) = state.lock() else {
        return plain_error(500, "Internal Server Error", "state lock poisoned");
    };
    let Some(col) = guard.collections.get_mut(slug) else {
        return plain_error(404, "Not Found", "unknown collection");
    };
    let Some(StoredEntry::Alive { etag, .. }) = col.entries.get(href).cloned() else {
        return plain_error(404, "Not Found", "resource not found");
    };
    if let Some(expected_raw) = req.header("if-match") {
        let expected = normalize_etag(expected_raw);
        if expected != "*" && etag != expected {
            return (
                412,
                "Precondition Failed",
                vec![("ETag", format!("\"{etag}\""))],
                b"ETag mismatch".to_vec(),
            );
        }
    }
    col.rev = col.rev.saturating_add(1);
    col.entries
        .insert(href.to_owned(), StoredEntry::Deleted { rev: col.rev });
    (204, "No Content", Vec::new(), Vec::new())
}

fn multistatus_response(xml: String) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    (
        207,
        "Multi-Status",
        vec![("Content-Type", "application/xml; charset=utf-8".to_owned())],
        xml.into_bytes(),
    )
}

fn plain_error(
    status: u16,
    reason: &'static str,
    msg: &str,
) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
    (
        status,
        reason,
        vec![("Content-Type", "text/plain; charset=utf-8".to_owned())],
        msg.as_bytes().to_vec(),
    )
}

pub(super) fn default_webcal_feed() -> IcsDocument {
    let cal_id = CalendarId::from_str("releases").expect("literal slug is valid");
    let mut m1 = CalendarEvent::new(
        EventUid::from_str("gds-0-1-beta@releases.gds.dev").expect("literal uid is valid"),
        cal_id.clone(),
        "GDS 0.1.0 Beta Tag",
        EventTiming::AllDay {
            start: NaiveDate::from_ymd_opt(2026, 12, 18).expect("valid date"),
            end_exclusive: NaiveDate::from_ymd_opt(2026, 12, 19).expect("valid date"),
        },
    );
    m1.description = "Public beta tarball and NixOS flake tag for GDS 0.1.".to_owned();
    m1.categories = vec!["release".to_owned()];

    let mut m2 = CalendarEvent::new(
        EventUid::from_str("gds-0-1-ga@releases.gds.dev").expect("literal uid is valid"),
        cal_id,
        "GDS 0.1.0 Stable Release",
        EventTiming::AllDay {
            start: NaiveDate::from_ymd_opt(2026, 12, 29).expect("valid date"),
            end_exclusive: NaiveDate::from_ymd_opt(2026, 12, 30).expect("valid date"),
        },
    );
    m2.description = "Stable release for Linux + Wayland desktops.".to_owned();
    m2.categories = vec!["release".to_owned()];

    let mut doc = IcsDocument::new(Some(ItipMethod::Publish), vec![m1, m2]);
    doc.name = Some("GDS Release Milestones".to_owned());
    doc
}
