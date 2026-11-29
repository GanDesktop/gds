use std::{cell::Cell, collections::HashMap};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mailparse::ParsedMail;
use percent_encoding::percent_decode_str;
use url::Url;

use crate::entities::message::{content_id, raster};

pub(super) struct Images {
    related: HashMap<String, (String, u64)>,
    pub remote: bool,
    // Repeated references otherwise multiply a single large MIME part in the document.
    inline_budget: Cell<usize>,
    pixels: Cell<u64>,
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
                if let Some(info) = raster::inspect(&bytes)
                    && info.mime == part.ctype.mimetype
                {
                    related.entry(id).or_insert_with(|| {
                        (
                            format!(
                                "data:{};base64,{}",
                                part.ctype.mimetype,
                                STANDARD.encode(bytes)
                            ),
                            info.pixels,
                        )
                    });
                }
            }
        }
        Self {
            related,
            remote,
            pixels: Cell::new(raster::PIXELS_PER_DOCUMENT),
            inline_budget: Cell::new(24 * 1024 * 1024),
        }
    }

    pub fn inline(&self, raw: &str) -> Option<String> {
        let (scheme, rest) = raw.trim().split_once(':')?;
        if scheme.eq_ignore_ascii_case("cid") {
            let id = percent_decode_str(rest).decode_utf8().ok()?;
            let (image, pixels) = self.related.get(id.as_ref())?;
            self.charge(image.len(), *pixels)?;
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
        let info = raster::inspect(&bytes)?;
        let kind = info.mime;
        if !mime.eq_ignore_ascii_case(kind) {
            return None;
        }
        self.charge(payload.len(), info.pixels)?;
        Some(format!("data:{kind};base64,{payload}"))
    }

    fn charge(&self, length: usize, pixels: u64) -> Option<()> {
        let remaining = self.inline_budget.get().checked_sub(length)?;
        self.pixels.set(self.pixels.get().checked_sub(pixels)?);
        self.inline_budget.set(remaining);
        Some(())
    }

    pub(super) fn remote_url(raw: &str) -> Option<Url> {
        let url = Url::parse(raw).ok()?;
        (matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none())
        .then_some(url)
    }

    pub fn img_src(&self, raw: &str) -> Option<String> {
        self.inline(raw).or_else(|| {
            self.remote
                .then(|| Self::remote_url(raw))
                .flatten()
                .map(Into::into)
        })
    }
}
