//! Visual formatting is stored separately from the native editor's UTF-8 text and IME state.
pub(crate) mod paste;
#[cfg(test)]
mod tests;
use serde::{Deserialize, Serialize};
use std::{fmt::Write, ops::Range};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Style {
    Bold,
    Italic,
    Link(String),
    Bullets,
    Numbers,
    Image(Uuid),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Span {
    pub range: Range<usize>,
    pub style: Style,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Format(pub Vec<Span>);

#[derive(Default)]
pub(crate) struct Fragment {
    pub body: String,
    pub format: Format,
}

pub(crate) fn link(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https" | "mailto") && !value.chars().any(char::is_control))
        .then(|| url.to_string())
}

pub(crate) fn cid(id: Uuid) -> String {
    format!("{id}@inline.gds-mail.local")
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}
fn same_group(a: &Style, b: &Style) -> bool {
    use Style::*;
    match (a, b) {
        (Bullets | Numbers, Bullets | Numbers) | (Link(_), Link(_)) => true,
        _ => a == b,
    }
}

impl Format {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn uses(&self, id: Uuid) -> bool {
        self.0.iter().any(|s| s.style == Style::Image(id))
    }
    pub fn span(&self, range: &Range<usize>, predicate: impl Fn(&Style) -> bool) -> Option<&Span> {
        self.0.iter().find(|s| {
            predicate(&s.style)
                && (overlaps(&s.range, range) || range.is_empty() && s.range.contains(&range.start))
        })
    }
    pub fn apply(&mut self, range: Range<usize>, style: Style) {
        if range.is_empty() {
            return;
        }
        let remove = self
            .0
            .iter()
            .any(|s| s.style == style && s.range.start <= range.start && range.end <= s.range.end);
        let mut retained = Vec::new();
        for span in self.0.drain(..) {
            if !same_group(&span.style, &style) || !overlaps(&span.range, &range) {
                retained.push(span);
                continue;
            }
            if span.range.start < range.start {
                retained.push(Span {
                    range: span.range.start..range.start,
                    style: span.style.clone(),
                });
            }
            if span.range.end > range.end {
                retained.push(Span {
                    range: range.end..span.range.end,
                    style: span.style,
                });
            }
        }
        if !remove {
            retained.push(Span { range, style });
        }
        retained.sort_by_key(|s| s.range.start);
        self.0 = retained;
    }
    /// Native text changes carry the new value, including composition commits and undo.
    pub fn changed(&mut self, previous: &str, next: &str) {
        if previous == next || self.is_empty() {
            return;
        }
        let prefix = previous
            .chars()
            .zip(next.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        let suffix = previous[prefix..]
            .chars()
            .rev()
            .zip(next[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        self.replaced(
            prefix..previous.len() - suffix,
            next.len() - prefix - suffix,
        );
    }
    pub fn replaced(&mut self, edited: Range<usize>, length: usize) {
        let shift = |p: usize| p - edited.end + edited.start + length;
        self.0.retain_mut(|s| {
            let r = &mut s.range;
            if r.end <= edited.start {
                return true;
            }
            if r.start >= edited.end {
                r.start = shift(r.start);
                r.end = shift(r.end);
                return true;
            }
            if matches!(s.style, Style::Image(_)) {
                return false;
            }
            if edited.start <= r.start && r.end <= edited.end {
                return false;
            }
            r.start = r.start.min(edited.start);
            r.end = if r.end >= edited.end {
                shift(r.end)
            } else {
                edited.start
            };
            r.start < r.end
        });
    }
    pub fn insert(&mut self, at: usize, incoming: Self) {
        self.0.extend(incoming.0.into_iter().map(|mut s| {
            s.range.start += at;
            s.range.end += at;
            s
        }));
        self.0.sort_by_key(|s| s.range.start);
    }
    pub fn lines<'a>(&'a self, body: &'a str) -> Vec<Line<'a>> {
        let mut lines = Vec::new();
        let mut begin = 0;
        let mut ordered: Vec<_> = self
            .0
            .iter()
            .filter(|s| !s.range.is_empty() && body.get(s.range.clone()).is_some())
            .collect();
        ordered.sort_by_key(|s| s.range.start);
        let mut pending = ordered.into_iter().peekable();
        let mut spans: Vec<&Span> = Vec::new();
        for value in body.split('\n') {
            let end = begin + value.len();
            spans.retain(|s| s.range.end > begin);
            while pending.peek().is_some_and(|s| s.range.start < end) {
                if let Some(s) = pending.next()
                    && s.range.end > begin
                {
                    spans.push(s);
                }
            }
            let list = spans.iter().find_map(|s| match s.style {
                Style::Bullets => Some(false),
                Style::Numbers => Some(true),
                _ => None,
            });
            let mut cuts = vec![begin, end];
            for s in &spans {
                cuts.extend([s.range.start.max(begin), s.range.end.min(end)]);
            }
            cuts.sort_unstable();
            cuts.dedup();
            let mut runs = Vec::new();
            for pair in cuts.windows(2) {
                let start = pair[0];
                let finish = pair[1];
                let mut r = Run {
                    text: &body[start..finish],
                    ..Run::default()
                };
                for s in &spans {
                    if !s.range.contains(&start) {
                        continue;
                    }
                    match &s.style {
                        Style::Bold => r.bold = true,
                        Style::Italic => r.italic = true,
                        Style::Link(href) => {
                            r.link = Some(href);
                            r.link_end = s.range.end == finish && &body[s.range.clone()] != href;
                        }
                        Style::Image(id) => {
                            r.image = Some(*id);
                            r.image_start = s.range.start == start;
                            r.alt = &body[s.range.clone()];
                        }
                        _ => {}
                    }
                }
                runs.push(r);
            }
            lines.push(Line { list, runs });
            begin = end + 1;
        }
        lines
    }
    pub fn alternatives(&self, body: &str) -> (String, String) {
        let mut plain = String::new();
        let mut html = String::from("<!doctype html><html><body style=\"white-space:pre-wrap\">");
        let mut previous = None;
        let mut number = 0;
        for (index, line) in self.lines(body).into_iter().enumerate() {
            if index > 0 {
                plain.push('\n');
            }
            if line.list != previous {
                close_list(&mut html, previous);
                if let Some(ordered) = line.list {
                    html.push_str(if ordered {
                        "<ol role=\"list\">"
                    } else {
                        "<ul>"
                    });
                }
                number = 0;
                previous = line.list;
            }
            match line.list {
                Some(ordered) => {
                    number += 1;
                    if ordered {
                        let _ = write!(plain, "{number}. ");
                        // An explicit marker also renders in readers without CSS counter support.
                        let _ = write!(
                            html,
                            "<li value=\"{number}\" style=\"list-style:none\"><span aria-hidden=\"true\">{number}. </span>"
                        );
                    } else {
                        html.push_str("<li>");
                        plain.push_str("• ");
                    }
                }
                None => html.push_str("<p>"),
            }
            if line.runs.is_empty() {
                html.push_str("<br>");
            }
            let mut anchor: Option<String> = None;
            for r in line.runs {
                plain.push_str(r.text);
                let href = r.link.and_then(link);
                if href != anchor {
                    if anchor.is_some() {
                        html.push_str("</a>");
                    }
                    if let Some(dest) = &href {
                        let _ = write!(html, "<a href=\"{}\">", escape(dest));
                    }
                    anchor = href;
                }
                if r.link_end
                    && let Some(dest) = &anchor
                {
                    let _ = write!(plain, " <{dest}>");
                }
                if r.bold {
                    html.push_str("<strong>");
                }
                if r.italic {
                    html.push_str("<em>");
                }
                if let Some(id) = r.image {
                    if r.image_start {
                        let _ = write!(
                            html,
                            "<img src=\"cid:{}\" alt=\"{}\">",
                            cid(id),
                            escape(r.alt)
                        );
                    }
                } else {
                    html.push_str(&escape(r.text));
                }
                if r.italic {
                    html.push_str("</em>");
                }
                if r.bold {
                    html.push_str("</strong>");
                }
            }
            if anchor.is_some() {
                html.push_str("</a>");
            }
            html.push_str(if line.list.is_some() { "</li>" } else { "</p>" });
        }
        close_list(&mut html, previous);
        html.push_str("</body></html>");
        (plain, html)
    }
}
fn close_list(html: &mut String, list: Option<bool>) {
    if let Some(order) = list {
        html.push_str(if order { "</ol>" } else { "</ul>" });
    }
}
pub(crate) struct Line<'a> {
    pub list: Option<bool>,
    pub runs: Vec<Run<'a>>,
}
#[derive(Default)]
pub(crate) struct Run<'a> {
    pub text: &'a str,
    pub bold: bool,
    pub italic: bool,
    pub link: Option<&'a str>,
    link_end: bool,
    pub image: Option<Uuid>,
    pub image_start: bool,
    pub alt: &'a str,
}
