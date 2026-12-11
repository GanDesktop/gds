//! Convert an untrusted clipboard document into the editor's closed formatting vocabulary.
use super::{Format, Fragment, Span, Style, link};
use anyhow::{Result, ensure};
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(crate) const MAX_BYTES: usize = 256 * 1024;

pub(crate) fn html(markup: &str) -> Result<Fragment> {
    mail_html(markup, &BTreeMap::new())
}

/// Only the caller's verified, locally decoded MIME parts can become image markers.
pub(crate) fn mail_html(
    markup: &str,
    images: &BTreeMap<String, (Uuid, String)>,
) -> Result<Fragment> {
    ensure!(markup.len() <= MAX_BYTES, "Pasted HTML is too large");
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(markup);
    let mut result = Fragment::default();
    visit(&dom.document, &mut result, 0, None, &mut 0, images)?;
    while result.body.ends_with([' ', '\n']) {
        result.body.pop();
    }
    for s in &mut result.format.0 {
        s.range.end = s.range.end.min(result.body.len());
    }
    result.format.0.retain(|s| s.range.start < s.range.end);
    Ok(result)
}
fn newline(s: &mut String) {
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
}
fn visit(
    node: &Handle,
    out: &mut Fragment,
    depth: usize,
    list: Option<bool>,
    seen: &mut usize,
    images: &BTreeMap<String, (Uuid, String)>,
) -> Result<()> {
    *seen += 1;
    ensure!(depth <= 64 && *seen <= 8192, "Pasted HTML is too complex");
    let (name, attr) = match &node.data {
        NodeData::Text { contents } => {
            for c in contents.borrow().chars() {
                if matches!(c, ' ' | '\n' | '\r' | '\t' | '\x0C') {
                    if !out.body.is_empty() && !out.body.ends_with([' ', '\n']) {
                        out.body.push(' ');
                    }
                } else {
                    out.body.push(c);
                }
            }
            return Ok(());
        }
        NodeData::Element { name, attrs, .. } => (name.local.as_ref(), Some(attrs)),
        NodeData::Document => ("", None),
        _ => return Ok(()),
    };
    if matches!(
        name,
        "head"
            | "script"
            | "style"
            | "iframe"
            | "object"
            | "embed"
            | "svg"
            | "math"
            | "form"
            | "template"
            | "video"
            | "audio"
            | "canvas"
            | "noscript"
    ) {
        return Ok(());
    }
    let attribute = |key: &str| {
        attr.and_then(|attrs| {
            attrs
                .borrow()
                .iter()
                .find(|a| a.name.local.as_ref() == key)
                .map(|a| a.value.to_string())
        })
    };
    if name == "img" {
        if let Some(src) = attribute("src")
            && let Some((scheme, key)) = src.split_once(':')
            && scheme.eq_ignore_ascii_case("cid")
            && let Some((id, name)) = images.get(key)
            && !out.format.uses(*id)
        {
            let start = out.body.len();
            let alt = attribute("alt")
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("[{name}]"));
            out.body.push_str(&alt);
            out.format.0.push(Span {
                range: start..out.body.len(),
                style: Style::Image(*id),
            });
            return Ok(());
        }
        if let Some(alt) = attribute("alt") {
            out.body.push_str(&alt);
        }
        return Ok(());
    }
    if name == "br" {
        out.body.push('\n');
        return Ok(());
    }
    let block = matches!(
        name,
        "p" | "div" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "tr" | "ul" | "ol"
    );
    if block {
        newline(&mut out.body);
    }
    let start = out.body.len();
    let style = match name {
        "b" | "strong" => Some(Style::Bold),
        "i" | "em" => Some(Style::Italic),
        "a" => attribute("href").and_then(|v| link(&v)).map(Style::Link),
        "li" => Some(if list == Some(true) {
            Style::Numbers
        } else {
            Style::Bullets
        }),
        _ => None,
    };
    let nested = match name {
        "ol" => Some(true),
        "ul" => Some(false),
        _ => list,
    };
    for child in node.children.borrow().iter() {
        visit(child, out, depth + 1, nested, seen, images)?;
    }
    let mut emphasis = Vec::new();
    if let Some(style) = style {
        emphasis.push(style);
    }
    if let Some(css) = attribute("style") {
        // Convert only the two visual properties represented by our editor.
        for (key, value) in css.split(';').filter_map(|part| part.split_once(':')) {
            let style = match (
                key.trim().to_ascii_lowercase().as_str(),
                value.trim().to_ascii_lowercase().as_str(),
            ) {
                ("font-weight", "bold" | "bolder" | "600" | "700" | "800" | "900") => {
                    Some(Style::Bold)
                }
                ("font-style", "italic" | "oblique") => Some(Style::Italic),
                _ => None,
            };
            if let Some(style) = style
                && !emphasis.contains(&style)
            {
                emphasis.push(style);
            }
        }
    }
    if start < out.body.len() {
        let Format(spans) = &mut out.format;
        ensure!(
            spans.len() + emphasis.len() <= 2048,
            "Too many pasted styles"
        );
        spans.extend(emphasis.into_iter().map(|style| Span {
            range: start..out.body.len(),
            style,
        }));
    }
    if block {
        newline(&mut out.body);
    }
    Ok(())
}
