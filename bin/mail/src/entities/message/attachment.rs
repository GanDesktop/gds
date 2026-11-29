//! Transfer-decoded MIME attachments, identified by their position in the MIME tree.
use std::sync::Arc;

use mailparse::{DispositionType, MailHeaderMap, ParsedMail};

pub(super) mod filename;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub struct ReceivedAttachment {
    pub(crate) tnef: Option<Arc<super::tnef::Envelope>>,
    pub(crate) calendar_method: Option<String>,
    pub(crate) invitation: Option<Arc<crate::entities::calendar::Invitation>>,
    pub part: String,
    pub name: String,
    pub mime: String,
    pub inline: bool,
    pub bytes: Result<Arc<[u8]>, String>,
}

pub(super) fn collect<'a>(
    root: &'a ParsedMail<'a>,
    bodies: [Option<&'a ParsedMail<'a>>; 2],
) -> Vec<ReceivedAttachment> {
    let mut result = Vec::new();
    visit(
        root,
        "1",
        false,
        bodies,
        &mut |part, id, filename, inline| {
            let extension = match part.ctype.mimetype.as_str() {
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                "application/pdf" => "pdf",
                "application/ms-tnef" | "application/vnd.ms-tnef" => "dat",
                "message/rfc822" | "message/global" => "eml",
                "text/calendar" => "ics",
                "text/plain" => "txt",
                "text/html" => "html",
                _ => "bin",
            };
            let fallback = format!("part-{id}.{extension}");
            let name = filename::safe_name(filename.as_deref().unwrap_or(""), &fallback);
            let bytes = super::mime::attachment_bytes(part)
                .map(Arc::<[u8]>::from)
                .map_err(|e| e.to_string());
            let original = || match &bytes {
                Ok(data) => (Arc::clone(data), false),
                Err(_) => {
                    use mailparse::body::Body;
                    let raw = match part.get_body_encoded() {
                        Body::Base64(b) | Body::QuotedPrintable(b) => b.get_raw(),
                        Body::SevenBit(b) | Body::EightBit(b) => b.get_raw(),
                        Body::Binary(b) => b.get_raw(),
                    };
                    (Arc::from(raw), true)
                }
            };
            let tnef = super::tnef::matches(
                &part.ctype.mimetype,
                filename.as_deref(),
                bytes.as_ref().ok().map(AsRef::as_ref),
            )
            .then(|| {
                let (payload, encoded) = original();
                Arc::new(super::tnef::Envelope::new(payload, encoded))
            });
            let invitation =
                crate::entities::calendar::matches(&part.ctype.mimetype, filename.as_deref()).then(
                    || {
                        let (payload, encoded) = original();
                        Arc::new(crate::entities::calendar::Invitation::new(
                            payload,
                            encoded,
                            part.ctype.params.get("charset").cloned(),
                        ))
                    },
                );
            result.push(ReceivedAttachment {
                calendar_method: (part.ctype.mimetype == "text/calendar")
                    .then(|| part.ctype.params.get("method").cloned())
                    .flatten(),
                tnef,
                invitation,
                part: id.to_owned(),
                name,
                mime: part.ctype.mimetype.clone(),
                inline,
                bytes,
            });
            false
        },
    );
    result
}

pub(super) fn named(part: &ParsedMail<'_>) -> bool {
    filename::declared(part).is_some()
}

/// Inspect MIME metadata without decoding attached files while indexing mail.
pub(crate) fn has_file(root: &ParsedMail<'_>) -> bool {
    visit(root, "1", false, [None, None], &mut |_, _, _, inline| {
        !inline
    })
}

/// Encoded MIME bytes occupied by complete attachment parts, including inline resources.
pub(crate) fn wire_bytes(root: &ParsedMail<'_>) -> usize {
    let bodies = ["text/html", "text/plain"]
        .map(|mime| super::body_matching(root, mime, None, &mut |_| true).map(|body| body.part));
    let mut bytes = 0;
    visit(root, "1", false, bodies, &mut |part, _, _, _| {
        bytes += part.raw_bytes.len();
        false
    });
    bytes.min(root.raw_bytes.len())
}

fn visit<'a>(
    part: &'a ParsedMail<'a>,
    id: &str,
    related_resource: bool,
    bodies: [Option<&'a ParsedMail<'a>>; 2],
    found: &mut impl FnMut(&ParsedMail<'_>, &str, Option<String>, bool) -> bool,
) -> bool {
    if bodies
        .into_iter()
        .flatten()
        .any(|body| std::ptr::eq(body, part))
    {
        return false;
    }
    let disposition = part.get_content_disposition();
    let explicit = disposition.disposition == DispositionType::Attachment;
    let mime = &part.ctype.mimetype;
    let filename = filename::declared(part);
    let inline = !explicit
        && (related_resource
            || part.headers.get_first_value("Content-ID").is_some()
            || part
                .headers
                .get_first_value("Content-Disposition")
                .is_some()
                && disposition.disposition == DispositionType::Inline);
    if !explicit && filename.is_none() && mime.starts_with("multipart/") {
        let related_root = part
            .ctype
            .params
            .get("start")
            .map(|start| start.trim_matches(['<', '>']));
        for (i, child) in part.subparts.iter().enumerate() {
            if crate::entities::receipts::is_machine_part(part, i, child) {
                continue;
            }
            let related = mime == "multipart/related"
                && match related_root {
                    Some(root) => super::content_id(child).as_deref() != Some(root),
                    None => i != 0,
                };
            // PGP/S/MIME signatures are MIME parts too and remain available as files.
            if visit(
                child,
                &format!("{id}.{}", i + 1),
                related_resource || related,
                bodies,
                found,
            ) {
                return true;
            }
        }
    } else if explicit
        || filename.is_some()
        || inline
        || !matches!(mime.as_str(), "text/plain" | "text/html")
    {
        return found(part, id, filename, inline);
    }
    false
}
