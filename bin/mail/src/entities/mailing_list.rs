//! RFC 2369 list commands and the RFC 8058 one-click advertisement.
use mailparse::{MailHeader, MailHeaderMap};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Subscribe,
    Unsubscribe,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct List {
    pub id: Option<String>,
    pub subscribe: Vec<Url>,
    pub unsubscribe: Vec<Url>,
    candidate: Option<Url>,
}

fn single<'a>(headers: &'a [MailHeader<'a>], name: &str) -> Option<&'a MailHeader<'a>> {
    let fields = headers.get_all_headers(name);
    (fields.len() == 1).then(|| fields[0])
}

// Remove RFC 5322 comments only between commands. A comma inside a URL is part of the URL.
fn skip_cfws(mut s: &str) -> &str {
    loop {
        s = s.trim_start_matches([' ', '\t', '\r', '\n']);
        if !s.starts_with('(') {
            return s;
        }
        let mut depth = 0usize;
        let mut escaped = false;
        let mut end = None;
        for (i, c) in s.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            return "";
        };
        s = &s[end..];
    }
}

fn commands(field: Option<&MailHeader<'_>>) -> Vec<Url> {
    let Some(field) = field else {
        return vec![];
    };
    let Ok(mut rest) = std::str::from_utf8(field.get_value_raw()) else {
        return vec![];
    };
    let mut urls = Vec::new();
    while let Some(item) = skip_cfws(rest).strip_prefix('<') {
        let Some((uri, tail)) = item.split_once('>') else {
            break;
        };
        let compact: String = uri
            .chars()
            .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
            .collect();
        if !compact.chars().any(char::is_control)
            && !compact.contains(['<', '\\'])
            && let Ok(url) = Url::parse(&compact)
            && match url.scheme() {
                "mailto" => url.host().is_none() && !url.path().is_empty(),
                "https" | "http" => {
                    url.host().is_some() && url.username().is_empty() && url.password().is_none()
                }
                _ => false,
            }
        {
            urls.push(url);
        }
        let Some(next) = skip_cfws(tail).strip_prefix(',') else {
            break;
        };
        rest = next;
    }
    urls
}

impl List {
    pub(crate) fn read(headers: &[MailHeader<'_>]) -> Option<Self> {
        let id = single(headers, "List-Id").and_then(|h| {
            let text = h.get_value();
            let (head, _) = text.rsplit_once('>')?;
            let (_, id) = head.rsplit_once('<')?;
            (!id.is_empty()
                && id.is_ascii()
                && !id
                    .bytes()
                    .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'<'))
            .then(|| id.to_owned())
        });
        let subscribe = commands(single(headers, "List-Subscribe"));
        let unsubscribe = commands(single(headers, "List-Unsubscribe"));
        if id.is_none() && subscribe.is_empty() && unsubscribe.is_empty() {
            return None;
        }
        let candidate = single(headers, "List-Unsubscribe-Post")
            .filter(|h| {
                h.get_value_raw()
                    .trim_ascii()
                    .eq_ignore_ascii_case(b"List-Unsubscribe=One-Click")
            })
            .filter(|_| headers.get_first_header("DKIM-Signature").is_some())
            .and_then(|_| {
                let mut web = unsubscribe
                    .iter()
                    .filter(|u| matches!(u.scheme(), "http" | "https"));
                let endpoint = web.next()?;
                (endpoint.scheme() == "https" && web.next().is_none()).then(|| endpoint.clone())
            });
        Some(Self {
            id,
            subscribe,
            unsubscribe,
            candidate,
        })
    }

    pub(crate) fn one_click_candidate(&self) -> Option<&Url> {
        self.candidate.as_ref()
    }
}

#[cfg(test)]
mod tests;
