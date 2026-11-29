use std::collections::BTreeMap;

use encoding_rs::{Encoding, UTF_8};
use mailparse::{MailHeaderMap, ParsedMail};
use percent_encoding::percent_decode_str;

pub(in crate::entities::message) fn declared(part: &ParsedMail<'_>) -> Option<String> {
    [
        ("Content-Disposition", "filename"),
        ("Content-Type", "name"),
    ]
    .into_iter()
    .find_map(|(header, key)| parameter(&part.headers.get_first_value(header)?, key))
}

// Read quoted strings before separating parameters. Otherwise an ordinary filename
// such as "notes; revised.txt" is cut in half by a semicolon inside the quotes.
fn parameters(value: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in value.chars().chain(std::iter::once(';')) {
        if escaped {
            field.push(c);
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if !quoted && c == ';' {
            if let Some((name, value)) = field.split_once('=') {
                fields.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
            }
            field.clear();
        } else {
            field.push(c);
        }
    }
    fields
}

pub(super) fn parameter(value: &str, name: &str) -> Option<String> {
    let params = parameters(value);
    let simple = params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, v)| v.clone());
    let prefix = format!("{name}*");
    let extended = params.iter().find(|(key, _)| key == &prefix);
    if let Some((_, value)) = extended
        && let Some(name) = decode_sections([(true, value.as_str())])
    {
        return Some(name);
    }
    let parts: BTreeMap<usize, _> = params
        .iter()
        .filter_map(|(key, value)| {
            let tail = key.strip_prefix(&prefix)?;
            let number = tail.strip_suffix('*').unwrap_or(tail).parse().ok()?;
            Some((number, (tail.ends_with('*'), value.as_str())))
        })
        .collect();
    if !parts.is_empty()
        && parts.keys().copied().eq(0..parts.len())
        && let Some(value) = decode_sections(parts.into_values())
    {
        return Some(value);
    }
    simple.filter(|name| !name.is_empty())
}

fn decode_sections<'a>(sections: impl IntoIterator<Item = (bool, &'a str)>) -> Option<String> {
    let mut encoding = UTF_8;
    let mut bytes = Vec::new();
    for (index, (encoded, chunk)) in sections.into_iter().enumerate() {
        let chunk = if index == 0 && encoded {
            let (charset, rest) = chunk.split_once('\'')?;
            let (_, value) = rest.split_once('\'')?;
            encoding = Encoding::for_label(charset.as_bytes())?;
            value
        } else {
            chunk
        };
        if encoded {
            bytes.extend(percent_decode_str(chunk));
        } else {
            bytes.extend_from_slice(chunk.as_bytes());
        }
    }
    let value = encoding.decode_without_bom_handling_and_without_replacement(&bytes)?;
    (!value.is_empty()).then(|| value.into_owned())
}

pub(crate) fn safe_name(value: &str, fallback: &str) -> String {
    let leaf = value.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let mut name = String::new();
    for c in leaf.chars().filter(|c| !c.is_control()) {
        if name.len() + c.len_utf8() > 230 {
            break;
        }
        name.push(c);
    }
    let name = name.trim();
    if matches!(name, "" | "." | "..") {
        fallback.to_owned()
    } else {
        name.to_owned()
    }
}
