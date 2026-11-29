//! Bounded MIME traversal shared by the mailbox, offline index and document renderer.
use std::borrow::Cow;

use anyhow::{Result, ensure};
use encoding_rs::Encoding;
use mailparse::{MailHeaderMap, ParsedMail, parse_mail};

pub(crate) const MAX_DOCUMENT: usize = 8 * 1024 * 1024;
const MAX_HEADERS: usize = 128 * 1024;
const MAX_PARTS: usize = 256;
const MAX_DEPTH: usize = 24;
const MAX_TEXT: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Issue {
    InvalidPart,
    StructureLimit,
    TextLimit,
    InvalidText,
    Charset,
    ImageLimit,
}

pub(crate) struct Mime<'a> {
    pub root: ParsedMail<'a>,
    pub issues: Vec<Issue>,
    pub header_len: usize,
}

pub(crate) fn note(issues: &mut Vec<Issue>, issue: Issue) {
    if !issues.contains(&issue) {
        issues.push(issue);
    }
}

pub(crate) fn parse(raw: &[u8]) -> Result<Mime<'_>> {
    ensure!(raw.len() <= MAX_DOCUMENT, "EML exceeds the 8 MiB limit");
    let mut parser = Parser {
        count: 0,
        issues: Vec::new(),
    };
    let header_len = header_end(raw);
    let root = parser.part(raw, 0, false).unwrap_or_else(|| {
        // The raw bytes remain available even with an unreadable outer header.
        parse_mail(b"Content-Type: multipart/mixed\r\n\r\n").expect("static empty MIME container")
    });
    Ok(Mime {
        root,
        issues: parser.issues,
        header_len,
    })
}

fn header_end(raw: &[u8]) -> usize {
    let mut offset = 0;
    for line in raw.split_inclusive(|&c| c == b'\n') {
        offset += line.len();
        if matches!(line, b"\r\n" | b"\n") {
            break;
        }
    }
    offset
}

struct Parser {
    count: usize,
    issues: Vec<Issue>,
}

impl Parser {
    fn part<'a>(&mut self, raw: &'a [u8], depth: usize, digest: bool) -> Option<ParsedMail<'a>> {
        if depth >= MAX_DEPTH || self.count >= MAX_PARTS {
            note(&mut self.issues, Issue::StructureLimit);
            return None;
        }
        self.count += 1;
        let end = header_end(raw);
        if end > MAX_HEADERS {
            note(&mut self.issues, Issue::StructureLimit);
            return None;
        }
        // Parse only the headers of a container. Recursing through named boundaries
        // here keeps mailparse's unbounded recursive entry point away from multipart data.
        let Ok(mut part) = parse_mail(&raw[..end]) else {
            note(&mut self.issues, Issue::InvalidPart);
            return None;
        };
        if !part.ctype.mimetype.starts_with("multipart/") {
            let Ok(mut leaf) = parse_mail(raw) else {
                note(&mut self.issues, Issue::InvalidPart);
                return None;
            };
            if digest && leaf.headers.get_first_header("Content-Type").is_none() {
                leaf.ctype.mimetype = "message/rfc822".into();
            }
            return Some(leaf);
        }
        part.raw_bytes = raw;
        let Some(boundary) = part
            .ctype
            .params
            .get("boundary")
            .filter(|b| !b.is_empty() && b.len() <= 200)
        else {
            note(&mut self.issues, Issue::InvalidPart);
            return Some(part);
        };
        let marker = format!("--{boundary}");
        let digest = part.ctype.mimetype == "multipart/digest";
        let mut start = None;
        let mut offset = end;
        for line in raw[end..].split_inclusive(|&c| c == b'\n') {
            let pos = offset;
            offset += line.len();
            let Some(tail) = line.strip_prefix(marker.as_bytes()) else {
                continue;
            };
            let tail = tail.trim_ascii_end();
            if !tail.is_empty() && tail != b"--" {
                continue;
            }
            if let Some(start) = start.take() {
                let bytes = &raw[start..pos];
                let bytes = bytes
                    .strip_suffix(b"\r\n")
                    .or_else(|| bytes.strip_suffix(b"\n"))
                    .unwrap_or(bytes);
                if let Some(child) = self.part(bytes, depth + 1, digest) {
                    part.subparts.push(child);
                }
            }
            if tail == b"--" {
                return Some(part);
            }
            if self.count >= MAX_PARTS || depth + 1 >= MAX_DEPTH {
                note(&mut self.issues, Issue::StructureLimit);
                return Some(part);
            }
            start = Some(offset);
        }
        note(&mut self.issues, Issue::InvalidPart);
        if let Some(start) = start
            && let Some(child) = self.part(&raw[start..], depth + 1, digest)
        {
            part.subparts.push(child);
        }
        Some(part)
    }
}

/// Keep malformed alternatives independent, so a valid sibling can still be read.
pub(crate) fn text(part: &ParsedMail<'_>, issues: &mut Vec<Issue>) -> Option<String> {
    let Ok(raw) = part.get_body_raw() else {
        note(issues, Issue::InvalidText);
        return None;
    };
    if raw.len() > MAX_TEXT {
        note(issues, Issue::TextLimit);
        return None;
    }
    let label = part.ctype.params.get("charset");
    let decoded = match label.and_then(|label| Encoding::for_label(label.as_bytes())) {
        Some(encoding) if !label.is_some_and(|v| v.eq_ignore_ascii_case("us-ascii")) => {
            let (text, _, replaced) = encoding.decode(&raw);
            if replaced {
                note(issues, Issue::Charset);
            }
            text
        }
        _ => {
            if label.is_some_and(|v| Encoding::for_label(v.as_bytes()).is_none()) {
                note(issues, Issue::Charset);
            }
            let text = String::from_utf8_lossy(&raw);
            if matches!(text, Cow::Owned(_)) {
                note(issues, Issue::Charset);
            }
            text
        }
    };
    Some(decoded.into_owned())
}

pub(crate) fn attachment_bytes(
    part: &ParsedMail<'_>,
) -> std::result::Result<Vec<u8>, mailparse::MailParseError> {
    if part.ctype.mimetype.starts_with("multipart/") {
        return Ok(part.raw_bytes[part.get_headers().get_raw_bytes().len()..].to_vec());
    }
    part.get_body_raw()
}

#[cfg(test)]
mod tests;
