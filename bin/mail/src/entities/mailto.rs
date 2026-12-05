//! Safe editable fields from RFC 6068. Link parameters never attach files or send mail.
use anyhow::{Context, Result, ensure};
use url::Url;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mailto {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
}
fn decode(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'%' {
            ensure!(
                bytes
                    .get(i + 1..i + 3)
                    .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)),
                "Invalid percent escape"
            );
        }
    }
    Ok(percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .context("Invalid UTF-8 in mailto link")?
        .into_owned())
}
fn addresses(field: &mut String, value: String) {
    if !value.is_empty() {
        if !field.is_empty() {
            field.push_str(", ");
        }
        field.push_str(&value);
    }
}
impl Mailto {
    pub(crate) fn parse(url: &Url) -> Result<Self> {
        ensure!(
            url.scheme() == "mailto" && url.host().is_none() && url.fragment().is_none(),
            "Invalid mailto URL"
        );
        let mut fields = Self {
            to: decode(url.path())?,
            ..Self::default()
        };
        for param in url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|s| !s.is_empty())
        {
            let (key, raw) = param
                .split_once('=')
                .context("Missing mailto field value")?;
            match decode(key)?.to_ascii_lowercase().as_str() {
                "to" => addresses(&mut fields.to, decode(raw)?),
                "cc" => addresses(&mut fields.cc, decode(raw)?),
                "bcc" => addresses(&mut fields.bcc, decode(raw)?),
                "subject" => fields.subject = decode(raw)?,
                "body" => fields.body = decode(raw)?.replace("\r\n", "\n").replace('\r', "\n"),
                _ => {}
            }
        }
        ensure!(
            ![&fields.to, &fields.cc, &fields.bcc, &fields.subject]
                .into_iter()
                .any(|s| s.chars().any(char::is_control)),
            "A mailto header contains a control character"
        );
        ensure!(
            !fields
                .body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n')),
            "Invalid control character in mailto body"
        );
        Ok(fields)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_addresses_literal_plus_and_multiline_utf8() {
        let link=Url::parse("mailto:first+tag@localhost?to=second%40localhost&cc=third@localhost&CC=fourth@localhost&bcc=hidden@localhost&subject=%E9%82%AE+A&body=first%0D%0Asecond&attach=file:///tmp/private").unwrap();
        let m = Mailto::parse(&link).unwrap();
        assert_eq!(
            (m.to.as_str(), m.cc.as_str(), m.bcc.as_str()),
            (
                "first+tag@localhost, second@localhost",
                "third@localhost, fourth@localhost",
                "hidden@localhost"
            )
        );
        assert_eq!(
            (m.subject.as_str(), m.body.as_str()),
            ("邮+A", "first\nsecond")
        );
        for url in [
            "mailto:x?subject=A%0AB",
            "mailto:x?cc=a%0D%0ABcc:b",
            "mailto:x?body=%FF",
            "mailto:x?subject=%2",
            "mailto://host/recipient",
        ] {
            assert!(Mailto::parse(&Url::parse(url).unwrap()).is_err());
        }
    }
}
