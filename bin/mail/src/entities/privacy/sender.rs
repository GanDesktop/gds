use mailparse::{MailAddr, MailHeaderMap, ParsedMail};

pub(crate) fn domain(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 253
        || !raw.is_ascii()
        || !raw.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(raw.to_ascii_lowercase())
}
fn address(raw: &str) -> Option<String> {
    let (local, d) = raw.rsplit_once('@')?;
    if local.is_empty()
        || local.contains('@')
        || local.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(format!("{local}@{}", domain(d)?))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Concern {
    From,
    Reply,
    Sender,
    Display,
}
#[derive(Debug, Clone, Default)]
pub(crate) struct Identity {
    pub address: Option<String>,
    pub domain: Option<String>,
    pub concerns: Vec<Concern>,
    pub from_fields: Vec<String>,
    pub replies: Vec<String>,
}
impl Identity {
    pub(crate) fn parse(mail: &ParsedMail<'_>) -> Self {
        let one = |key| {
            let fields = mail.headers.get_all_headers(key);
            let [h] = fields.as_slice() else { return None };
            let parsed = mailparse::addrparse_header(h).ok()?;
            let [MailAddr::Single(sender)] = &parsed[..] else {
                return None;
            };
            Some((address(&sender.addr)?, sender.display_name.clone()))
        };
        let sender = one("From");
        let from = sender.as_ref().map(|(a, _)| a.clone());
        let mut concerns = Vec::new();
        if from.is_none() {
            concerns.push(Concern::From);
        }
        let replies = mail.headers.get_all_values("Reply-To");
        if !replies.is_empty() && !one("Reply-To").is_some_and(|(s, _)| Some(&s) == from.as_ref()) {
            concerns.push(Concern::Reply);
        }
        if mail.headers.get_first_header("Sender").is_some()
            && !one("Sender").is_some_and(|(s, _)| Some(&s) == from.as_ref())
        {
            concerns.push(Concern::Sender);
        }
        if let Some((addr, Some(label))) = sender
            && label.contains('@')
            && address(label.trim()).as_ref() != Some(&addr)
        {
            concerns.push(Concern::Display);
        }
        Self {
            domain: from
                .as_ref()
                .and_then(|a| a.rsplit_once('@'))
                .map(|(_, d)| d.to_owned()),
            address: from,
            concerns,
            from_fields: mail.headers.get_all_values("From"),
            replies,
        }
    }
}
