use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, bail};
use mailparse::{DispositionType, MailHeaderMap, ParsedMail};
use zgui_image::ImageBytes;

mod attachment;
mod labels;
pub(crate) mod mime;
pub(crate) mod raster;
pub(crate) mod tnef;
pub(crate) mod x;
pub(crate) use attachment::{ReceivedAttachment, filename::safe_name, has_file, wire_bytes};
mod html;
pub(crate) mod passages;
pub(crate) use html::{Align, Cell, Document, Group, Node, caption};

pub struct Message {
    pub(crate) receipt: Option<super::receipts::Receipt>,
    pub mailing_list: Option<super::mailing_list::List>,
    pub identity: super::privacy::Identity,
    pub digest: [u8; 32],
    pub has_receiver_signature: bool,
    pub body_cached: bool,
    pub flags: Vec<String>,
    pub labels: Vec<labels::Tag>,
    pub issues: Vec<mime::Issue>,
    pub nesting: u8,
    pub raw: Arc<[u8]>,
    header_bytes: usize,
    pub attachments: Vec<ReceivedAttachment>,
    /// IMAP generation and UID within the active account and folder.
    pub remote_id: Option<(u32, u32)>,
    pub local_id: Option<String>,
    /// RFC message identity, shared by a submission and its delivered copies.
    pub message_id: Option<String>,
    pub reply_to: String,
    pub to: String,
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

fn body_matching<'a, 'm>(
    part: &'a ParsedMail<'m>,
    mime: &str,
    group: Option<&'a ParsedMail<'m>>,
    accepts: &mut impl FnMut(&ParsedMail<'m>) -> bool,
) -> Option<Body<'a, 'm>> {
    if part.get_content_disposition().disposition == DispositionType::Attachment
        || part.ctype.mimetype == mime
            && super::calendar::matches(mime, attachment::filename::declared(part).as_deref())
    {
        return None;
    }
    match part.ctype.mimetype.as_str() {
        t if t == mime && accepts(part) => Some(Body {
            part,
            related: group,
        }),
        "multipart/alternative" => part
            .subparts
            .iter()
            .rev()
            .find_map(|p| body_matching(p, mime, group, accepts)),
        "multipart/related" => {
            let root = match part.ctype.params.get("start") {
                Some(id) => part
                    .subparts
                    .iter()
                    .find(|p| content_id(p).as_deref() == Some(id.trim_matches(['<', '>']))),
                None => part.subparts.first(),
            }?;
            body_matching(root, mime, Some(part), accepts)
        }
        "multipart/report" => part
            .subparts
            .first()
            .and_then(|p| body_matching(p, mime, group, accepts)),
        "multipart/mixed" | "multipart/signed" => part
            .subparts
            .iter()
            .filter(|p| !attachment::named(p))
            .find_map(|p| body_matching(p, mime, group, accepts)),
        _ => None,
    }
}

pub(crate) fn decoded_body<'a, 'm>(
    part: &'a ParsedMail<'m>,
    wanted: &str,
    issues: &mut Vec<mime::Issue>,
) -> Option<(Body<'a, 'm>, String)> {
    let mut decoded = None;
    let selected = body_matching(part, wanted, None, &mut |candidate| {
        decoded = mime::text(candidate, issues);
        decoded.is_some()
    })?;
    Some((selected, decoded?))
}

impl Message {
    pub fn load(path: &Path) -> Result<Self> {
        let max_bytes = mime::MAX_DOCUMENT as u64;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(max_bytes + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max_bytes {
            bail!("EML exceeds the 8 MiB limit");
        }
        Self::parse(&bytes)
    }

    pub fn headers(&self) -> &[u8] {
        &self.raw[..self.header_bytes]
    }

    pub fn nested(bytes: &[u8], parent_depth: u8) -> Result<Self> {
        anyhow::ensure!(
            parent_depth < 8,
            "The eight-level attached-message preview limit was reached"
        );
        let mut mail = Self::parse(bytes)?;
        mail.nesting = parent_depth + 1;
        Ok(mail)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mime::Mime {
            root: mail,
            mut issues,
            header_len,
        } = mime::parse(bytes)?;
        let html_part = decoded_body(&mail, "text/html", &mut issues);
        let plain_part = decoded_body(&mail, "text/plain", &mut issues);
        let attachments = attachment::collect(
            &mail,
            [
                html_part.as_ref().map(|(b, _)| b.part),
                plain_part.as_ref().map(|(b, _)| b.part),
            ],
        );
        let mut images = HashMap::new();
        let mut pixels = raster::PIXELS_PER_DOCUMENT;
        if let Some(group) = html_part.as_ref().and_then(|(b, _)| b.related) {
            for part in &group.subparts {
                if matches!(
                    part.ctype.mimetype.as_str(),
                    "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                ) && let Some(id) = content_id(part)
                    && let Ok(data) = part.get_body_raw()
                {
                    if let Some(info) = raster::inspect(&data)
                        && info.mime == part.ctype.mimetype
                        && info.pixels <= pixels
                    {
                        pixels -= info.pixels;
                        images.entry(id).or_insert_with(|| ImageBytes::new(data));
                    } else {
                        mime::note(&mut issues, mime::Issue::ImageLimit);
                    }
                }
            }
        }
        let html = html_part.map(|(_, s)| Document::parse(&s));
        let plain = plain_part.map(|(_, s)| s);
        let has_plain_part = plain.is_some();
        let text = plain
            .or_else(|| html.as_ref().map(Document::plain))
            .unwrap_or_default();
        if !has_plain_part && html.is_none() && attachments.is_empty() && issues.is_empty() {
            mime::note(&mut issues, mime::Issue::InvalidPart);
        }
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
        use sha2::Digest;
        Ok(Self {
            mailing_list: super::mailing_list::List::read(&mail.headers),
            receipt: super::receipts::parse(&mail),
            identity: super::privacy::Identity::parse(&mail),
            digest: sha2::Sha256::digest(bytes).into(),
            has_receiver_signature: mail.headers.get_first_header("DKIM-Signature").is_some()
                && mail
                    .headers
                    .get_first_header("Authentication-Results")
                    .is_some(),
            body_cached: true,
            labels: vec![],
            flags: vec![],
            raw: Arc::from(bytes),
            header_bytes: header_len,
            issues,
            nesting: 0,
            attachments,
            remote_id: None,
            local_id: None,
            message_id: mail.headers.get_first_value("Message-ID"),
            to: mail.headers.get_all_values("To").join(", "),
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
