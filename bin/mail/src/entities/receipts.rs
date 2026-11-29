//! RFC 3464 delivery reports and RFC 8098 message disposition notifications.
//! Only the outer envelope and its report's second, machine-readable part count.
use mailparse::{MailAddr, MailHeaderMap, ParsedMail, addrparse_header};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const MAX_REPORT_BYTES: usize = 512 * 1024;
const MAX_RECIPIENTS: usize = 2048;

#[derive(Debug)]
pub(crate) enum Receipt {
    Report(Report),
    Request(Request),
    Unavailable,
    Legacy(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Delivery,
    Read,
    Other,
}
#[derive(Debug)]
pub(crate) struct Report {
    pub kind: Kind,
    pub envelope: String,
    pub recipients: Vec<Outcome>,
    pub incomplete: bool,
}
#[derive(Debug, Clone)]
pub(crate) struct Outcome {
    pub recipient: String,
    pub action: String,
    pub status: String,
    pub diagnostic: String,
    pub raw: String,
}
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub destinations: Vec<String>,
    pub original_recipient: Option<String>,
    pub message_id: Option<String>,
    pub key: String,
}

fn one_line(value: &str) -> bool {
    !value.is_empty() && value.len() <= 950 && !value.chars().any(char::is_control)
}
pub(crate) fn canonical(value: &str) -> Option<String> {
    let addr = super::identity::mailbox(value).ok()?;
    let (local, domain) = addr.rsplit_once('@')?;
    if !one_line(&addr)
        || addr.len() > 254
        || addr.contains(['<', '>'])
        || domain.contains([' ', ',', ';', '@'])
    {
        return None;
    }
    Some(format!("{local}@{}", domain.to_ascii_lowercase()))
}
fn message_id(value: &str) -> Option<String> {
    let id = value.strip_prefix('<')?.strip_suffix('>')?;
    (one_line(value)
        && id.contains('@')
        && !id
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '<' | '>')))
    .then(|| value.to_owned())
}
fn machine_kind(mime: &str) -> Kind {
    match mime
        .rsplit('/')
        .next()
        .unwrap_or(mime)
        .to_ascii_lowercase()
        .as_str()
    {
        "delivery-status" | "global-delivery-status" => Kind::Delivery,
        "disposition-notification" | "global-disposition-notification" => Kind::Read,
        _ => Kind::Other,
    }
}
pub(crate) fn is_machine_part(
    parent: &ParsedMail<'_>,
    index: usize,
    part: &ParsedMail<'_>,
) -> bool {
    if parent.ctype.mimetype != "multipart/report"
        || index != 1
        || !part.ctype.mimetype.starts_with("message/")
    {
        return false;
    }
    let kind = machine_kind(&part.ctype.mimetype);
    kind != Kind::Other
        && parent
            .ctype
            .params
            .get("report-type")
            .is_some_and(|v| machine_kind(v) == kind)
}
fn report(mail: &ParsedMail<'_>, kind: Kind) -> Report {
    let mut result = Report {
        kind,
        envelope: String::new(),
        recipients: vec![],
        incomplete: true,
    };
    let Some(part) = mail.subparts.get(1) else {
        return result;
    };
    if kind == Kind::Other
        || !part.ctype.mimetype.starts_with("message/")
        || machine_kind(&part.ctype.mimetype) != kind
    {
        return result;
    }
    let Ok(raw) = part.get_body_raw() else {
        return result;
    };
    let over = raw.len() > MAX_REPORT_BYTES;
    let raw =
        String::from_utf8_lossy(&raw[..raw.len().min(MAX_REPORT_BYTES)]).replace("\r\n", "\n");
    let mut sections = raw
        .split("\n\n")
        .filter(|s| !s.trim().is_empty())
        .peekable();
    if kind == Kind::Delivery {
        result.envelope = sections.next().unwrap_or_default().trim().to_owned();
    }
    let mut invalid = false;
    for block in sections.by_ref().take(MAX_RECIPIENTS) {
        let block = block.trim_end();
        let fields = mailparse::parse_headers(block.as_bytes()).ok();
        let field = |name: &str| {
            fields
                .as_ref()
                .and_then(|(headers, _)| headers.get_first_value(name))
                .unwrap_or_default()
        };
        let recipient = field("Final-Recipient");
        let action = field(if kind == Kind::Delivery {
            "Action"
        } else {
            "Disposition"
        });
        let status = field("Status");
        let diagnostic = field(if kind == Kind::Delivery {
            "Diagnostic-Code"
        } else {
            "Error"
        });
        invalid |= recipient.is_empty()
            || action.is_empty()
            || (kind == Kind::Delivery && status.is_empty());
        result.recipients.push(Outcome {
            recipient,
            action,
            status,
            diagnostic,
            raw: block.to_owned(),
        });
    }
    result.incomplete = invalid
        || over
        || sections.next().is_some()
        || result.recipients.is_empty()
        || (kind == Kind::Read && result.recipients.len() != 1);
    result
}
pub(crate) fn parse(mail: &ParsedMail<'_>) -> Option<Receipt> {
    let headers = &mail.headers;
    let mime = &mail.ctype.mimetype;
    if mime == "multipart/report" {
        let kind = mail
            .ctype
            .params
            .get("report-type")
            .map_or(Kind::Other, |t| machine_kind(t));
        return Some(Receipt::Report(report(mail, kind)));
    }
    let request = headers.get_all_headers("Disposition-Notification-To");
    if request.is_empty() {
        return headers
            .get_first_value("X-Failed-Recipients")
            .filter(|v| !v.is_empty())
            .map(Receipt::Legacy);
    }
    let blocked = mail.ctype.mimetype.starts_with("message/")
        || request.len() != 1
        || headers
            .get_all_values("Auto-Submitted")
            .iter()
            .any(|v| !v.trim().eq_ignore_ascii_case("no"))
        || headers.get_first_header("List-Id").is_some()
        || headers.get_first_header("X-Failed-Recipients").is_some()
        || headers
            .get_all_values("Return-Path")
            .iter()
            .any(|v| v.trim() == "<>")
        || headers
            .get_all_values("Disposition-Notification-Options")
            .iter()
            .any(|v| {
                v.split(';').any(|p| {
                    !p.split_once('=').is_some_and(|(_, val)| {
                        val.split(',')
                            .next()
                            .is_some_and(|i| i.trim().eq_ignore_ascii_case("optional"))
                    })
                })
            });
    let Some(addresses) = (!blocked)
        .then(|| addrparse_header(request[0]).ok())
        .flatten()
    else {
        return Some(Receipt::Unavailable);
    };
    let mut seen = HashSet::new();
    let mut destinations = Vec::new();
    for address in addresses.iter() {
        let MailAddr::Single(a) = address else {
            return Some(Receipt::Unavailable);
        };
        let Some(addr) = canonical(&a.addr) else {
            return Some(Receipt::Unavailable);
        };
        if seen.insert(addr.clone()) {
            destinations.push(addr);
        }
    }
    if destinations.is_empty() || destinations.len() > 100 {
        return Some(Receipt::Unavailable);
    }
    let original_recipient = headers.get_first_value("Original-Recipient").filter(|v| {
        one_line(v)
            && v.split_once(';')
                .is_some_and(|(ty, addr)| !ty.trim().is_empty() && !addr.trim().is_empty())
    });
    let mid = headers
        .get_first_value("Message-ID")
        .and_then(|v| message_id(v.trim()));
    // Missing IDs occur in real mail. Exclude mutable delivery trace headers from the fallback.
    let key = mid.clone().unwrap_or_else(|| {
        let mut hash = Sha256::new();
        for name in ["From", "Date", "To", "Subject", "Content-Type"] {
            hash.update(headers.get_first_value(name).unwrap_or_default().as_bytes());
            hash.update([0]);
        }
        if let Ok((_, start)) = mailparse::parse_headers(mail.raw_bytes) {
            hash.update(&mail.raw_bytes[start..]);
        }
        format!("sha256:{:x}", hash.finalize())
    });
    Some(Receipt::Request(Request {
        destinations,
        original_recipient,
        message_id: mid,
        key,
    }))
}

#[cfg(test)]
mod tests;
