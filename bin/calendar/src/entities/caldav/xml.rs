//! WebDAV (RFC 4918), CalDAV (RFC 4791), and Collection Sync (RFC 6578) XML builders & `roxmltree` parsers.
use super::super::ics::read::parse_color;
use super::super::model::Rgb;
use super::super::recurrence::DateWindow;
use super::CalDavError;
use chrono::{DateTime, NaiveTime, Utc};
use roxmltree::{Document, Node};

pub(super) const NS_DAV: &str = "DAV:";
pub(super) const NS_CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
pub(super) const NS_APPLE: &str = "http://apple.com/ns/ical/";
pub(super) const NS_CS: &str = "http://calendarserver.org/ns/";

pub(super) fn propfind_principal_xml() -> &'static str {
    concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<d:propfind xmlns:d="DAV:">"#,
        r#"<d:prop><d:current-user-principal/></d:prop>"#,
        r#"</d:propfind>"#,
    )
}

pub(super) fn propfind_calendar_home_xml() -> &'static str {
    concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">"#,
        r#"<d:prop><c:calendar-home-set/></d:prop>"#,
        r#"</d:propfind>"#,
    )
}

pub(super) fn propfind_collections_xml() -> &'static str {
    concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" "#,
        r#"xmlns:a="http://apple.com/ns/ical/" xmlns:cs="http://calendarserver.org/ns/">"#,
        r#"<d:prop>"#,
        r#"<d:resourcetype/>"#,
        r#"<d:displayname/>"#,
        r#"<c:calendar-description/>"#,
        r#"<a:calendar-color/>"#,
        r#"<cs:getctag/>"#,
        r#"<d:sync-token/>"#,
        r#"<c:supported-calendar-component-set/>"#,
        r#"</d:prop>"#,
        r#"</d:propfind>"#,
    )
}

pub(super) fn report_sync_collection_xml(sync_token: Option<&str>) -> String {
    let token = sync_token.map(escape_xml).unwrap_or_default();
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="utf-8"?>"#,
            r#"<d:sync-collection xmlns:d="DAV:">"#,
            r#"<d:sync-token>{}</d:sync-token>"#,
            r#"<d:sync-level>1</d:sync-level>"#,
            r#"<d:prop><d:getetag/></d:prop>"#,
            r#"</d:sync-collection>"#,
        ),
        token
    )
}

pub(super) fn report_calendar_multiget_xml(hrefs: &[String]) -> String {
    let mut xml = String::from(concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<c:calendar-multiget xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">"#,
        r#"<d:prop><d:getetag/><c:calendar-data/></d:prop>"#,
    ));
    for href in hrefs {
        xml.push_str("<d:href>");
        xml.push_str(&escape_xml(href));
        xml.push_str("</d:href>");
    }
    xml.push_str("</c:calendar-multiget>");
    xml
}

pub(super) fn report_calendar_query_xml(window: Option<DateWindow>) -> String {
    let time_filter = match window {
        Some(win) => {
            let start = win.start.and_time(NaiveTime::MIN).format("%Y%m%dT%H%M%SZ");
            let end = win
                .end_exclusive
                .and_time(NaiveTime::MIN)
                .format("%Y%m%dT%H%M%SZ");
            format!(r#"<c:time-range start="{start}" end="{end}"/>"#)
        }
        None => String::new(),
    };
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="utf-8"?>"#,
            r#"<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">"#,
            r#"<d:prop><d:getetag/><c:calendar-data/></d:prop>"#,
            r#"<c:filter><c:comp-filter name="VCALENDAR">"#,
            r#"<c:comp-filter name="VEVENT">{}</c:comp-filter>"#,
            r#"</c:comp-filter></c:filter>"#,
            r#"</c:calendar-query>"#,
        ),
        time_filter
    )
}

pub(super) fn report_vtodo_query_xml() -> &'static str {
    concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">"#,
        r#"<d:prop><d:getetag/><c:calendar-data/></d:prop>"#,
        r#"<c:filter><c:comp-filter name="VCALENDAR">"#,
        r#"<c:comp-filter name="VTODO"/>"#,
        r#"</c:comp-filter></c:filter>"#,
        r#"</c:calendar-query>"#,
    )
}

pub(super) fn mkcalendar_xml(display_name: &str, color: Rgb, description: &str) -> String {
    let desc_tag = if description.is_empty() {
        String::new()
    } else {
        format!(
            "<c:calendar-description>{}</c:calendar-description>",
            escape_xml(description)
        )
    };
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="utf-8"?>"#,
            r#"<c:mkcalendar xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" "#,
            r#"xmlns:a="http://apple.com/ns/ical/">"#,
            r#"<d:set><d:prop>"#,
            r#"<d:displayname>{}</d:displayname>"#,
            r#"<a:calendar-color>{}</a:calendar-color>"#,
            r#"{}"#,
            r#"</d:prop></d:set></c:mkcalendar>"#,
        ),
        escape_xml(display_name),
        escape_xml(&color.to_string()),
        desc_tag,
    )
}

#[derive(Debug, Clone, Default)]
pub(super) struct MkcalendarRequest {
    pub display_name: Option<String>,
    pub color: Option<Rgb>,
    pub description: Option<String>,
}

pub(super) fn parse_mkcalendar_request(xml: &str) -> Result<MkcalendarRequest, CalDavError> {
    if xml.trim().is_empty() {
        return Ok(MkcalendarRequest::default());
    }
    let doc = Document::parse(xml).map_err(|e| CalDavError::Xml(e.to_string()))?;
    let root = doc.root_element();
    if !is_tag(root, NS_CALDAV, "mkcalendar") {
        return Err(CalDavError::Xml(format!(
            "expected CALDAV:mkcalendar root, got {:?}",
            root.tag_name().name()
        )));
    }
    let mut out = MkcalendarRequest::default();
    for node in root.descendants().filter(Node::is_element) {
        match (node.tag_name().namespace(), node.tag_name().name()) {
            (Some(NS_DAV), "displayname") => out.display_name = text_non_empty(node),
            (Some(NS_APPLE), "calendar-color") => {
                out.color = text_non_empty(node).and_then(|s| parse_color(&s));
            }
            (Some(NS_CALDAV), "calendar-description") => out.description = text_non_empty(node),
            _ => {}
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default)]
pub(super) struct DavResponse {
    pub href: String,
    pub status: Option<u16>,
    pub is_calendar: bool,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub color: Option<Rgb>,
    pub ctag: Option<String>,
    pub sync_token: Option<String>,
    pub etag: Option<String>,
    pub calendar_data: Option<String>,
    pub current_user_principal: Option<String>,
    pub calendar_home_set: Option<String>,
    pub supported_components: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct MultiStatus {
    pub sync_token: Option<String>,
    pub responses: Vec<DavResponse>,
}

pub(super) fn parse_multistatus(xml: &str) -> Result<MultiStatus, CalDavError> {
    let doc = Document::parse(xml).map_err(|e| CalDavError::Xml(e.to_string()))?;
    let root = doc.root_element();
    if !is_tag(root, NS_DAV, "multistatus") {
        return Err(CalDavError::Xml(format!(
            "expected DAV:multistatus root, got {:?}",
            root.tag_name().name()
        )));
    }
    let mut out = MultiStatus::default();
    for child in root.children().filter(Node::is_element) {
        if is_tag(child, NS_DAV, "sync-token") {
            out.sync_token = child
                .text()
                .map(|t| t.trim().to_owned())
                .filter(|s| !s.is_empty());
        } else if is_tag(child, NS_DAV, "response") {
            out.responses.push(parse_response_node(child));
        }
    }
    Ok(out)
}

fn parse_response_node(node: Node<'_, '_>) -> DavResponse {
    let mut resp = DavResponse::default();
    for child in node.children().filter(Node::is_element) {
        if is_tag(child, NS_DAV, "href") {
            if let Some(t) = child.text() {
                resp.href = t.trim().to_owned();
            }
        } else if is_tag(child, NS_DAV, "status") {
            if let Some(t) = child.text() {
                resp.status = parse_status_code(t);
            }
        } else if is_tag(child, NS_DAV, "propstat") {
            let propstat_status = child
                .children()
                .find(|n| is_tag(*n, NS_DAV, "status"))
                .and_then(|n| n.text())
                .and_then(parse_status_code);
            if propstat_status.is_some_and(|code| !(200..300).contains(&code)) {
                continue;
            }
            if resp.status.is_none() {
                resp.status = propstat_status;
            }
            if let Some(prop) = child.children().find(|n| is_tag(*n, NS_DAV, "prop")) {
                extract_props(prop, &mut resp);
            }
        }
    }
    resp
}

fn extract_props(prop_node: Node<'_, '_>, resp: &mut DavResponse) {
    for p in prop_node.children().filter(Node::is_element) {
        let name = p.tag_name().name();
        let ns = p.tag_name().namespace();
        match (ns, name) {
            (Some(NS_DAV), "resourcetype") => {
                if p.children().any(|c| is_tag(c, NS_CALDAV, "calendar")) {
                    resp.is_calendar = true;
                }
            }
            (Some(NS_DAV), "displayname") => {
                resp.display_name = text_non_empty(p);
            }
            (Some(NS_CALDAV), "calendar-description") => {
                resp.description = text_non_empty(p);
            }
            (Some(NS_APPLE), "calendar-color") => {
                resp.color = text_non_empty(p).and_then(|s| parse_color(&s));
            }
            (Some(NS_CS), "getctag") => {
                resp.ctag = text_non_empty(p);
            }
            (Some(NS_DAV), "sync-token") => {
                resp.sync_token = text_non_empty(p);
            }
            (Some(NS_DAV), "getetag") => {
                resp.etag = text_non_empty(p).map(|s| normalize_etag(&s));
            }
            (Some(NS_CALDAV), "calendar-data") => {
                resp.calendar_data = p.text().map(str::to_owned);
            }
            (Some(NS_DAV), "current-user-principal") => {
                resp.current_user_principal = first_child_href(p);
            }
            (Some(NS_CALDAV), "calendar-home-set") => {
                resp.calendar_home_set = first_child_href(p);
            }
            (Some(NS_CALDAV), "supported-calendar-component-set") => {
                resp.supported_components = p
                    .children()
                    .filter(|c| is_tag(*c, NS_CALDAV, "comp"))
                    .filter_map(|c| c.attribute("name").map(str::to_ascii_uppercase))
                    .collect();
            }
            _ => {}
        }
    }
}

/// Incoming `REPORT` request parsed by the loopback server.
#[derive(Debug, Clone)]
pub(super) enum ReportRequest {
    SyncCollection {
        sync_token: Option<String>,
    },
    CalendarMultiget {
        hrefs: Vec<String>,
    },
    CalendarQuery {
        start: Option<DateTime<Utc>>,
        end: Option<DateTime<Utc>>,
        component: Option<String>,
    },
}

pub(super) fn parse_report_request(xml: &str) -> Result<ReportRequest, CalDavError> {
    let doc = Document::parse(xml).map_err(|e| CalDavError::Xml(e.to_string()))?;
    let root = doc.root_element();
    if is_tag(root, NS_DAV, "sync-collection") {
        let sync_token = root
            .children()
            .find(|n| is_tag(*n, NS_DAV, "sync-token"))
            .and_then(text_non_empty);
        return Ok(ReportRequest::SyncCollection { sync_token });
    }
    if is_tag(root, NS_CALDAV, "calendar-multiget") {
        let hrefs = root
            .children()
            .filter(|n| is_tag(*n, NS_DAV, "href"))
            .filter_map(text_non_empty)
            .collect();
        return Ok(ReportRequest::CalendarMultiget { hrefs });
    }
    if is_tag(root, NS_CALDAV, "calendar-query") {
        let component = root
            .descendants()
            .filter(|n| is_tag(*n, NS_CALDAV, "comp-filter"))
            .filter_map(|n| n.attribute("name").map(str::to_ascii_uppercase))
            .find(|name| name != "VCALENDAR");
        let range = root
            .descendants()
            .find(|n| is_tag(*n, NS_CALDAV, "time-range"));
        let start = range
            .and_then(|n| n.attribute("start"))
            .and_then(parse_utc_rfc5545);
        let end = range
            .and_then(|n| n.attribute("end"))
            .and_then(parse_utc_rfc5545);
        return Ok(ReportRequest::CalendarQuery {
            start,
            end,
            component,
        });
    }
    Err(CalDavError::Xml(format!(
        "unsupported REPORT root {:?}",
        root.tag_name().name()
    )))
}

pub(super) fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

pub(super) fn normalize_etag(raw: &str) -> String {
    raw.trim()
        .strip_prefix("W/")
        .unwrap_or(raw.trim())
        .trim_matches('"')
        .to_owned()
}

fn is_tag(node: Node<'_, '_>, ns: &str, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name && node.tag_name().namespace() == Some(ns)
}

fn text_non_empty(node: Node<'_, '_>) -> Option<String> {
    node.text()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn first_child_href(node: Node<'_, '_>) -> Option<String> {
    node.children()
        .find(|c| is_tag(*c, NS_DAV, "href"))
        .and_then(text_non_empty)
}

fn parse_status_code(line: &str) -> Option<u16> {
    line.split_whitespace().nth(1)?.parse().ok()
}

fn parse_utc_rfc5545(raw: &str) -> Option<DateTime<Utc>> {
    let stripped = raw.trim().strip_suffix('Z')?;
    chrono::NaiveDateTime::parse_from_str(stripped, "%Y%m%dT%H%M%S")
        .ok()
        .map(|dt| dt.and_utc())
}
