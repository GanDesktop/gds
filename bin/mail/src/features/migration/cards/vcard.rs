//! vCard 3.0 / 4.0 contact properties. Unfold UTF-8 bytes before decoding;
//! a property can start with an Apple-style group and contain quoted parameters.
//! Reference formats: RFC 2426 and RFC 6350. Unsupported properties are reported per card.
use super::*;
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader},
};

#[derive(Default)]
struct Card {
    version: String,
    full_name: String,
    structured_name: String,
    emails: Vec<String>,
    uid: Option<String>,
    kind: String,
    unsupported: BTreeSet<String>,
    error: Option<String>,
}
fn separator(s: &str) -> Option<usize> {
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        }
        if c == ':' && !quoted {
            return Some(i);
        }
    }
    None
}
fn text_parts(raw: &str, structured: bool) -> Vec<String> {
    let mut values = Vec::new();
    let mut value = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => value.push(' '),
                Some(c) => value.push(c),
                None => value.push('\\'),
            },
            ';' if structured => values.push(std::mem::take(&mut value)),
            ',' if structured => value.push(' '),
            _ => value.push(c),
        }
    }
    values.push(value);
    values
}
fn text_value(raw: &str) -> String {
    text_parts(raw, false)
        .pop()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

impl Card {
    fn read(&mut self, line: &[u8]) {
        let Ok(line) = std::str::from_utf8(line) else {
            self.error = Some("Expected a UTF-8 vCard".into());
            return;
        };
        let Some(split) = separator(line) else {
            self.error = Some("Malformed vCard property".into());
            return;
        };
        let mut head = line[..split].split(';');
        let name = head
            .next()
            .unwrap_or_default()
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let raw = &line[split + 1..];
        if ["EMAIL", "FN", "N", "UID"].contains(&name.as_str())
            && head.any(|p| {
                let param = p.to_ascii_uppercase();
                param.starts_with("ENCODING=")
                    || (param.starts_with("CHARSET=")
                        && !matches!(param.as_str(), "CHARSET=UTF-8" | "CHARSET=\"UTF-8\""))
            })
        {
            self.error = Some(format!("Unsupported property encoding for {name}"));
            return;
        }
        match name.as_str() {
            "VERSION" => self.version = raw.trim().to_owned(),
            "KIND" | "X-ADDRESSBOOKSERVER-KIND" => self.kind = raw.trim().to_ascii_lowercase(),
            "FN" if self.full_name.is_empty() => self.full_name = text_value(raw),
            "N" if self.structured_name.is_empty() => {
                let parts = text_parts(raw, true);
                self.structured_name = [3, 1, 2, 0, 4]
                    .into_iter()
                    .filter_map(|i| parts.get(i))
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            "UID" => {
                let uid = text_value(raw);
                if !uid.is_empty() {
                    self.uid = Some(uid);
                }
            }
            "EMAIL" => {
                let addr = text_value(raw);
                let plain = addr
                    .get(..7)
                    .filter(|p| p.eq_ignore_ascii_case("mailto:"))
                    .and_then(|_| addr.get(7..))
                    .unwrap_or(&addr);
                if !plain.is_empty() {
                    self.emails.push(plain.to_owned());
                }
            }
            "N" | "FN" | "REV" | "PRODID" => (),
            _ => {
                self.unsupported.insert(name);
            }
        }
    }
    fn finish(self, number: usize) -> Item {
        let source = format!("vCard {number}");
        if !matches!(self.version.as_str(), "3.0" | "4.0") {
            return Item::issue(
                source,
                State::Unsupported,
                format!("Unsupported vCard version: {}", self.version),
            );
        }
        if !self.kind.is_empty() && !matches!(self.kind.as_str(), "individual" | "org" | "location")
        {
            return Item::issue(
                source,
                State::Unsupported,
                format!("Unsupported vCard kind: {}", self.kind),
            );
        }
        if let Some(error) = self.error {
            return Item::issue(source, State::Failed, error);
        }
        let name = if self.full_name.is_empty() {
            self.structured_name
        } else {
            self.full_name
        };
        Item::contact(
            source,
            Candidate::new(&name, &self.emails, self.uid),
            self.unsupported.into_iter().collect(),
        )
    }
}

struct Reader {
    current: Option<Card>,
    number: usize,
    items: Vec<Item>,
    outside: bool,
}
impl Reader {
    fn line(&mut self, line: &[u8]) {
        if line.is_empty() {
            return;
        }
        if line.eq_ignore_ascii_case(b"BEGIN:VCARD") {
            if self.current.is_some() {
                self.items.push(Item::issue(
                    format!("vCard {}", self.number),
                    State::Failed,
                    "Missing END:VCARD",
                ));
            }
            self.outside = false;
            self.current = Some(Card::default());
            self.number += 1;
        } else if line.eq_ignore_ascii_case(b"END:VCARD") && self.current.is_some() {
            if let Some(card) = self.current.take() {
                self.items.push(card.finish(self.number));
            }
        } else if let Some(card) = &mut self.current {
            card.read(line);
        } else if !self.outside {
            self.items.push(Item::issue(
                format!("Before vCard {}", self.number + 1),
                State::Failed,
                "Data outside a vCard block",
            ));
            self.outside = true;
        }
    }
}
pub(super) fn parse(input: &mut dyn Read, running: &dyn Fn() -> bool) -> Result<Vec<Item>> {
    let mut source = BufReader::new(input);
    let mut parser = Reader {
        current: None,
        number: 0,
        items: Vec::new(),
        outside: false,
    };
    let mut logical = Vec::new();
    let mut physical = Vec::new();
    let mut first = true;
    loop {
        ensure!(running(), "Migration preview cancelled");
        physical.clear();
        if source.read_until(b'\n', &mut physical)? == 0 {
            break;
        }
        if physical.last() == Some(&b'\n') {
            physical.pop();
        }
        if physical.last() == Some(&b'\r') {
            physical.pop();
        }
        let bytes = if first {
            first = false;
            physical.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&physical)
        } else {
            &physical
        };
        if matches!(bytes.first(), Some(b' ' | b'\t')) {
            logical.extend_from_slice(&bytes[1..]);
        } else {
            parser.line(&logical);
            logical.clear();
            logical.extend_from_slice(bytes);
        }
    }
    parser.line(&logical);
    if parser.current.is_some() {
        parser.items.push(Item::issue(
            format!("vCard {}", parser.number),
            State::Failed,
            "Missing END:VCARD",
        ));
    }
    if parser.items.is_empty() {
        parser.items.push(Item::issue(
            "vCard file".into(),
            State::Unsupported,
            "No vCards found",
        ));
    }
    Ok(parser.items)
}
