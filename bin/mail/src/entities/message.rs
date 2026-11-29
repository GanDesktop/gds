use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use mailparse::{DispositionType, MailHeaderMap, ParsedMail};
use zgui_image::ImageBytes;

mod attachment;
pub(crate) use attachment::{ReceivedAttachment, filename::safe_name};
mod html;
pub(crate) use html::{Align, Cell, Document, Group, Node};

pub struct Message {
    pub body_cached: bool,
    pub raw: Arc<[u8]>,
    header_bytes: usize,
    pub attachments: Vec<ReceivedAttachment>,
    /// IMAP generation and UID within the active account and folder.
    pub remote_id: Option<(u32, u32)>,
    pub reply_to: String,
    pub subject: String,
    pub from: String,
    pub sender_label: String,
    pub sender_address: Option<String>,
    pub sent_at: Option<SystemTime>,
    pub html: Option<Document>,
    pub text: String,
    pub has_plain_part: bool,
    pub images: HashMap<String, ImageBytes>,
}

pub(crate) struct Body<'a, 'm> {
    pub(crate) part: &'a ParsedMail<'m>,
    pub(crate) related: Option<&'a ParsedMail<'m>>,
}

pub(crate) fn content_id(part: &ParsedMail<'_>) -> Option<String> {
    part.headers
        .get_first_value("Content-ID")
        .map(|id| id.trim().trim_matches(['<', '>']).to_owned())
}

pub(crate) fn body<'a, 'm>(
    part: &'a ParsedMail<'m>,
    mime: &str,
    group: Option<&'a ParsedMail<'m>>,
) -> Option<Body<'a, 'm>> {
    if part.get_content_disposition().disposition == DispositionType::Attachment {
        return None;
    }
    match part.ctype.mimetype.as_str() {
        t if t == mime => Some(Body {
            part,
            related: group,
        }),
        "multipart/alternative" => part
            .subparts
            .iter()
            .rev()
            .find_map(|p| body(p, mime, group)),
        "multipart/related" => {
            let root = match part.ctype.params.get("start") {
                Some(id) => part
                    .subparts
                    .iter()
                    .find(|p| content_id(p).as_deref() == Some(id.trim_matches(['<', '>']))),
                None => part.subparts.first(),
            }?;
            body(root, mime, Some(part))
        }
        "multipart/mixed" | "multipart/signed" => part
            .subparts
            .iter()
            .filter(|p| !attachment::named(p))
            .find_map(|p| body(p, mime, group)),
        _ => None,
    }
}

impl Message {
    pub fn load(path: &Path) -> Result<Self> {
        const MAX_BYTES: u64 = 8 * 1024 * 1024;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            bail!("EML exceeds the 8 MiB limit");
        }
        Self::parse(&bytes)
    }

    pub fn headers(&self) -> &[u8] {
        &self.raw[..self.header_bytes]
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mail = mailparse::parse_mail(bytes)?;
        let html_part = body(&mail, "text/html", None);
        let plain_part = body(&mail, "text/plain", None);
        let attachments = attachment::collect(
            &mail,
            [
                html_part.as_ref().map(|b| b.part),
                plain_part.as_ref().map(|b| b.part),
            ],
        );
        let mut images = HashMap::new();
        if let Some(group) = html_part.as_ref().and_then(|b| b.related) {
            for part in &group.subparts {
                if matches!(
                    part.ctype.mimetype.as_str(),
                    "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                ) && let Some(id) = content_id(part)
                    && let Ok(data) = part.get_body_raw()
                {
                    images.insert(id, ImageBytes::new(data));
                }
            }
        }
        let html = html_part
            .map(|b| b.part.get_body().map(|s| Document::parse(&s)))
            .transpose()?;
        let plain = plain_part.map(|b| b.part.get_body()).transpose()?;
        let has_plain_part = plain.is_some();
        let text = plain
            .or_else(|| html.as_ref().map(Document::plain))
            .or_else(|| (!attachments.is_empty()).then(String::new))
            .context("EML has no displayable text/html or text/plain MIME body")?;
        let from = mail.headers.get_first_value("From").unwrap_or_default();
        let (sender_label, sender_address) = mail
            .headers
            .get_first_header("From")
            .and_then(|h| mailparse::addrparse_header(h).ok())
            .and_then(|list| match &list[..] {
                [mailparse::MailAddr::Single(sender)] => Some(
                    match sender
                        .display_name
                        .as_ref()
                        .filter(|n| !n.is_empty() && *n != &sender.addr)
                    {
                        Some(name) => (name.clone(), Some(sender.addr.clone())),
                        None => (sender.addr.clone(), None),
                    },
                ),
                _ => None,
            })
            .unwrap_or_else(|| (from.clone(), None));
        let sent_at = mail
            .headers
            .get_first_value("Date")
            .and_then(|date| mailparse::dateparse(&date).ok())
            .and_then(|seconds| {
                let offset = Duration::from_secs(seconds.unsigned_abs());
                if seconds < 0 {
                    UNIX_EPOCH.checked_sub(offset)
                } else {
                    UNIX_EPOCH.checked_add(offset)
                }
            });
        Ok(Self {
            body_cached: true,
            raw: Arc::from(bytes),
            header_bytes: mail.get_headers().get_raw_bytes().len(),
            attachments,
            remote_id: None,
            reply_to: mail
                .headers
                .get_first_value("Reply-To")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| mail.headers.get_first_value("From"))
                .unwrap_or_default(),
            subject: mail.headers.get_first_value("Subject").unwrap_or_default(),
            from,
            sender_label,
            sender_address,
            sent_at,
            html,
            text,
            has_plain_part,
            images,
        })
    }
}
