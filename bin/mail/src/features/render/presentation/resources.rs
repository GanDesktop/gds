use std::{cell::Cell, collections::HashMap};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mailparse::ParsedMail;
use percent_encoding::percent_decode_str;
use url::Url;

use crate::entities::message::content_id;

pub(super) struct Images {
    related: HashMap<String, String>,
    pub remote: bool,
    // Repeated references otherwise multiply a single large MIME part in the document.
    inline_budget: Cell<usize>,
}

impl Images {
    pub fn new(group: Option<&ParsedMail<'_>>, remote: bool) -> Self {
        let mut related = HashMap::new();
        if let Some(group) = group {
            for part in &group.subparts {
                let Some(id) = content_id(part) else { continue };
                // RFC 2387 makes the related group authoritative even when its
                // referenced image also has Content-Disposition: attachment.
                if !matches!(
                    part.ctype.mimetype.as_str(),
                    "image/png" | "image/gif" | "image/jpeg" | "image/webp"
                ) {
                    continue;
                }
                let Ok(bytes) = part.get_body_raw() else {
                    continue;
                };
                if raster_type(&bytes) == Some(part.ctype.mimetype.as_str()) {
                    related.entry(id).or_insert_with(|| {
                        format!(
                            "data:{};base64,{}",
                            part.ctype.mimetype,
                            STANDARD.encode(bytes)
                        )
                    });
                }
            }
        }
        Self {
            related,
            remote,
            inline_budget: Cell::new(24 * 1024 * 1024),
        }
    }

    pub fn inline(&self, raw: &str) -> Option<String> {
        let (scheme, rest) = raw.trim().split_once(':')?;
        if scheme.eq_ignore_ascii_case("cid") {
            let id = percent_decode_str(rest).decode_utf8().ok()?;
            let image = self.related.get(id.as_ref())?;
            self.charge(image.len())?;
            return Some(image.clone());
        }
        if !scheme.eq_ignore_ascii_case("data") {
            return None;
        }
        let (metadata, payload) = rest.split_once(',')?;
        let (mime, encoding) = metadata.split_once(';')?;
        if !encoding.eq_ignore_ascii_case("base64") || payload.len() > self.inline_budget.get() {
            return None;
        }
        let bytes = STANDARD.decode(payload).ok()?;
        let kind = raster_type(&bytes)?;
        if !mime.eq_ignore_ascii_case(kind) {
            return None;
        }
        self.charge(payload.len())?;
        Some(format!("data:{kind};base64,{payload}"))
    }

    fn charge(&self, length: usize) -> Option<()> {
        self.inline_budget
            .set(self.inline_budget.get().checked_sub(length)?);
        Some(())
    }

    pub fn img_src(&self, raw: &str) -> Option<String> {
        self.inline(raw).or_else(|| {
            let url = Url::parse(raw).ok()?;
            (self.remote && matches!(url.scheme(), "https" | "http") && url.has_host())
                .then(|| url.into())
        })
    }
}

fn raster_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some("image/webp");
    }
    None
}
