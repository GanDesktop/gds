use super::Response;
use crate::{
    entities::{attachment::ThreadHeaders, message::Message},
    features::draft::Fields,
};
use anyhow::{Result, anyhow};
use mailparse::{MailAddr, MailHeaderMap, SingleInfo, addrparse, addrparse_header, parse_headers};
use std::collections::HashSet;

fn addresses(headers: &[mailparse::MailHeader<'_>], name: &str) -> Vec<SingleInfo> {
    headers
        .get_all_headers(name)
        .into_iter()
        .filter_map(|h| addrparse_header(h).ok())
        .flat_map(|list| {
            list.iter()
                .cloned()
                .flat_map(|addr| match addr {
                    MailAddr::Single(a) => vec![a],
                    MailAddr::Group(g) => g.addrs,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn ids(input: &str) -> Vec<String> {
    input
        .split_whitespace()
        .filter(|id| {
            let Some(s) = id.strip_prefix('<').and_then(|s| s.strip_suffix('>')) else {
                return false;
            };
            let Some((local, domain)) = s.split_once('@') else {
                return false;
            };
            !local.is_empty()
                && !domain.is_empty()
                && !s.contains(['<', '>'])
                && !domain.contains('@')
                && s.is_ascii()
                && !s.bytes().any(|b| b.is_ascii_control())
        })
        .map(ToOwned::to_owned)
        .collect()
}

pub(super) fn create(
    message: &Message,
    mode: Response,
    own: &[String],
    quote_label: &str,
    forward_label: &str,
) -> Result<Fields> {
    let headers = parse_headers(&message.raw).map(|v| v.0).unwrap_or_default();
    let original = message.text.as_str();
    if mode == Response::ForwardAsAttachment {
        let name = format!(
            "{}.eml",
            crate::entities::message::safe_name(&message.subject, "message")
        );
        let mut attachment =
            crate::entities::attachment::Attachment::from_bytes(name, message.raw.clone());
        attachment.mime = Some("message/rfc822".into());
        return Ok(Fields {
            subject: prefix("Fwd:", &message.subject),
            attachments: vec![attachment],
            ..Fields::default()
        });
    }
    if mode == Response::Forward {
        let mut details = vec![forward_label.to_owned()];
        for name in ["From", "Date", "Subject", "To", "Cc"] {
            if let Some(value) = headers.get_first_value(name) {
                details.push(format!("{name}: {value}"));
            }
        }
        let mut fields = Fields {
            subject: prefix("Fwd:", &message.subject),
            body: format!("\n\n{}\n\n{original}", details.join("\n")),
            ..Default::default()
        };
        // Forward ordinary attachment parts; inline resources belong to the original HTML.
        for part in message.attachments.iter().filter(|a| !a.inline) {
            let bytes = part
                .bytes
                .clone()
                .map_err(|e| anyhow!("{}: {e}", part.name))?;
            let mut attachment =
                crate::entities::attachment::Attachment::from_bytes(part.name.clone(), bytes);
            attachment.mime = Some(part.mime.clone());
            fields.attachments.push(attachment);
        }
        return Ok(fields);
    }
    let mut used: HashSet<_> = own
        .iter()
        .filter_map(|s| addrparse(s).ok())
        .flat_map(|list| {
            list.iter()
                .filter_map(|a| {
                    if let MailAddr::Single(v) = a {
                        Some(v.addr.to_ascii_lowercase())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut unique = |list: Vec<SingleInfo>| {
        list.into_iter()
            .filter(|a| used.insert(a.addr.to_ascii_lowercase()))
            .map(|a| a.to_string())
            .collect::<Vec<_>>()
    };
    let mut authors = addresses(&headers, "Reply-To");
    if authors.is_empty() {
        authors = addresses(&headers, "From");
    }
    let mut to = unique(authors);
    let mut cc = Vec::new();
    if mode == Response::ReplyAll || to.is_empty() {
        let additional = unique(addresses(&headers, "To"));
        if to.is_empty() {
            to = additional;
        } else {
            cc.extend(additional);
        }
        if mode == Response::ReplyAll {
            cc.extend(unique(addresses(&headers, "Cc")));
        }
    }
    let parent = headers
        .get_first_value("Message-ID")
        .and_then(|s| ids(&s).into_iter().next());
    let mut references = ids(&headers
        .get_first_value("References")
        .or_else(|| headers.get_first_value("In-Reply-To"))
        .unwrap_or_default());
    if let Some(id) = &parent
        && !references.contains(id)
    {
        references.push(id.clone());
    }
    let quote = original
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Fields {
        to: to.join(", "),
        cc: cc.join(", "),
        subject: prefix("Re:", &message.subject),
        body: format!("\n\n{} {quote_label}\n{quote}", message.from),
        thread: ThreadHeaders {
            in_reply_to: parent,
            references,
        },
        ..Default::default()
    })
}
fn prefix(marker: &str, subject: &str) -> String {
    if subject
        .get(..marker.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(marker))
    {
        subject.to_owned()
    } else {
        format!("{marker} {subject}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE:&[u8]=b"From: Author <author@example.test>\r\nReply-To: Discussion <list@example.test>\r\nTo: Me <me@example.test>, \"Name, One\" <cc@example.test>, First <first@example.test>\r\nCc: cC@example.test, ME@example.test\r\nBcc: hidden@example.test\r\nSubject: Field notes\r\nMessage-ID: <current@example.test>\r\nReferences: <older@example.test>\r\n\r\nline one\r\n> prior quote\r\n";
    #[test]
    fn reply_all_excludes_self_duplicates_and_bcc_but_keeps_display_names_and_thread() {
        let message = Message::parse(SOURCE).unwrap();
        let fields = create(
            &message,
            Response::ReplyAll,
            &["ME@example.test".into()],
            "wrote:",
            "Forwarded",
        )
        .unwrap();
        assert!(fields.to.contains("list@example.test"));
        let cc = addrparse(&fields.cc).unwrap();
        assert_eq!(cc.len(), 2);
        assert!(fields.cc.contains("Name, One"));
        assert!(!fields.cc.contains("ME@"));
        assert!(fields.bcc.is_empty());
        assert!(fields.body.contains("> line one\n> > prior quote"));
        assert_eq!(
            fields.thread.references,
            ["<older@example.test>", "<current@example.test>"]
        );
        assert_eq!(
            fields.thread.in_reply_to.as_deref(),
            Some("<current@example.test>")
        );
    }
    #[test]
    fn reply_only_and_forward_are_distinct_new_compositions() {
        let message = Message::parse(SOURCE).unwrap();
        let reply = create(&message, Response::Reply, &[], "wrote:", "Forwarded").unwrap();
        assert!(reply.cc.is_empty() && reply.to.contains("list@example.test"));
        let forward = create(&message, Response::Forward, &[], "wrote:", "Forwarded").unwrap();
        assert_eq!(forward.subject, "Fwd: Field notes");
        assert!(forward.to.is_empty());
        assert!(
            forward.thread.in_reply_to.is_none()
                && forward.body.contains("From: Author")
                && !forward.body.contains("hidden@example.test")
        );
    }
    #[test]
    fn replies_preserve_nested_quotes_indentation_and_final_empty_lines() {
        let source = "From: Lin <lin@localhost>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n  原信  \r\n\r\n> 引用\r\n> > 更早的信\r\n \t\r\n\r\n";
        let message = Message::parse(source.as_bytes()).unwrap();
        let fields = create(&message, Response::Reply, &[], "写道", "转发").unwrap();
        assert!(
            fields
                .body
                .ends_with(">   原信  \n> \n> > 引用\n> > > 更早的信\n>  \t\n> "),
            "{:?}",
            fields.body
        );
    }

    #[test]
    fn forward_as_attachment_preserves_the_whole_message() {
        let message = Message::parse(SOURCE).expect("local input");
        let fields = create(
            &message,
            Response::ForwardAsAttachment,
            &[],
            "wrote",
            "forwarded",
        )
        .expect("EML attachment");
        assert!(fields.to.is_empty() && fields.cc.is_empty() && fields.body.is_empty());
        assert_eq!(fields.attachments.len(), 1);
        let part = &fields.attachments[0];
        assert_eq!(part.mime.as_deref(), Some("message/rfc822"));
        assert_eq!(part.name, "Field notes.eml");
        assert_eq!(part.bytes.as_deref(), Some(SOURCE));
    }
}
