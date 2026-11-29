//! Transfer-decoded MIME attachments, identified by their position in the MIME tree.
use std::sync::Arc;

use mailparse::{DispositionType, MailHeaderMap, ParsedMail};

pub(super) mod filename;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub struct ReceivedAttachment {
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
    visit(root, "1", false, bodies, &mut result);
    result
}

pub(super) fn named(part: &ParsedMail<'_>) -> bool {
    filename::declared(part).is_some()
}

fn visit<'a>(
    part: &'a ParsedMail<'a>,
    id: &str,
    related_resource: bool,
    bodies: [Option<&'a ParsedMail<'a>>; 2],
    out: &mut Vec<ReceivedAttachment>,
) {
    if bodies
        .into_iter()
        .flatten()
        .any(|body| std::ptr::eq(body, part))
    {
        return;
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
            let related = mime == "multipart/related"
                && match related_root {
                    Some(root) => super::content_id(child).as_deref() != Some(root),
                    None => i != 0,
                };
            // PGP/S/MIME signatures are MIME parts too and remain available as files.
            visit(
                child,
                &format!("{id}.{}", i + 1),
                related_resource || related,
                bodies,
                out,
            );
        }
    } else if explicit
        || filename.is_some()
        || inline
        || !matches!(mime.as_str(), "text/plain" | "text/html")
    {
        let extension = match mime.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "application/pdf" => "pdf",
            "message/rfc822" | "message/global" => "eml",
            "text/plain" => "txt",
            "text/html" => "html",
            _ => "bin",
        };
        let fallback = format!("part-{id}.{extension}");
        let name = filename::safe_name(filename.as_deref().unwrap_or(""), &fallback);
        out.push(ReceivedAttachment {
            part: id.to_owned(),
            name,
            mime: mime.clone(),
            inline,
            bytes: super::mime::attachment_bytes(part)
                .map(Arc::from)
                .map_err(|e| e.to_string()),
        });
    }
}
