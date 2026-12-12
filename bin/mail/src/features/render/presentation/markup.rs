use std::collections::{HashMap, hash_map::Entry};

use html5ever::{Attribute, namespace_url, ns};
use markup5ever_rcdom::{Handle, NodeData};
use url::Url;

use super::{
    ThemeSupport,
    css::{self, ThemeCollector},
    resources::Images,
};

fn head(output: &mut String) {
    output.push_str(r#"<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'none'; img-src data:; style-src 'unsafe-inline'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; connect-src 'none'; font-src 'none'; media-src 'none'"><meta name="referrer" content="no-referrer"><meta name="viewport" content="width=device-width, initial-scale=1"><style>:where(html){color-scheme:light dark;font-family:sans-serif}body{overflow-wrap:break-word}a{text-decoration:underline}img{max-width:100%}</style>"#);
}

pub(super) fn plain(text: &str) -> String {
    let mut out = String::from("<!doctype html><html><head>");
    head(&mut out);
    // Keep text-art alignment and supply a glyph fallback for CJK punctuation.
    out.push_str(r#"</head><body><pre style="white-space:pre-wrap;font:1rem/1.5 monospace,'Noto Sans Mono CJK SC',sans-serif">"#);
    escape(&mut out, text);
    out.push_str("</pre></body></html>");
    out
}

pub(super) fn render(root: &Handle, images: Images, base: Option<&Url>) -> super::Prepared {
    let mut out = String::from("<!doctype html>");
    let mut links = LinkTargets {
        base,
        ..Default::default()
    };
    let theme = ThemeCollector::default();
    write(root, &mut out, &images, &mut links, &theme, 0);
    let theme_support = if theme.explicit_dark_css() {
        ThemeSupport::ExplicitDarkCss
    } else if !theme.has_color_styling() {
        ThemeSupport::PlainOrUnstyled
    } else if theme.color_scheme_dark() {
        ThemeSupport::DeclaredColorScheme
    } else {
        ThemeSupport::LightOnly
    };
    super::Prepared {
        html: out,
        links: links.destinations,
        remote_images: images.into_remote_urls(),
        theme_support,
    }
}

use crate::shared::markup::escape;

fn keep_element(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "head"
            | "body"
            | "style"
            | "title"
            | "a"
            | "abbr"
            | "address"
            | "article"
            | "aside"
            | "b"
            | "bdi"
            | "bdo"
            | "big"
            | "blockquote"
            | "br"
            | "caption"
            | "center"
            | "cite"
            | "code"
            | "col"
            | "colgroup"
            | "dd"
            | "del"
            | "dfn"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "figcaption"
            | "figure"
            | "font"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "i"
            | "img"
            | "ins"
            | "kbd"
            | "label"
            | "li"
            | "main"
            | "mark"
            | "nav"
            | "ol"
            | "p"
            | "picture"
            | "pre"
            | "q"
            | "rp"
            | "rt"
            | "ruby"
            | "s"
            | "samp"
            | "section"
            | "small"
            | "span"
            | "strike"
            | "strong"
            | "sub"
            | "sup"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "time"
            | "tr"
            | "tt"
            | "u"
            | "ul"
            | "var"
            | "wbr"
    )
}

fn inspect_meta_theme(attrs: &[Attribute], theme: &ThemeCollector) {
    let mut name = None;
    let mut content = None;
    for attr in attrs {
        if attr.name.ns != ns!() {
            continue;
        }
        match attr.name.local.as_ref() {
            "name" => name = Some(attr.value.as_ref()),
            "content" => content = Some(attr.value.as_ref()),
            _ => {}
        }
    }
    if let (Some(name), Some(content)) = (name, content)
        && (name.eq_ignore_ascii_case("color-scheme")
            || name.eq_ignore_ascii_case("supported-color-schemes"))
    {
        css::record_color_scheme_value(content, theme);
    }
}

fn attributes(
    out: &mut String,
    tag: &str,
    attrs: &[Attribute],
    images: &Images,
    theme: &ThemeCollector,
) {
    for attr in attrs {
        if attr.name.ns != ns!() {
            continue;
        }
        let key = attr.name.local.as_ref();
        let raw = attr.value.as_ref();
        if matches!(
            key,
            "bgcolor" | "color" | "text" | "link" | "vlink" | "alink"
        ) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("transparent") {
                theme.mark_color_styling();
            }
        }
        let value = match key {
            "style" => css::declarations(raw, images, theme),
            "media" if tag == "style" => {
                if css::media_query_targets_dark(raw) {
                    theme.mark_explicit_dark_css();
                }
                raw.to_owned()
            }
            "alt" if tag == "img" => raw.to_owned(),
            "background" if matches!(tag, "td" | "th" | "table" | "body" | "tr") => {
                let Some(src) = images.resolve(raw) else {
                    continue;
                };
                theme.mark_color_styling();
                src
            }
            "class" | "id" | "dir" | "lang" | "title" | "role" | "hidden" | "align" | "valign"
            | "width" | "height" | "bgcolor" | "border" | "cellspacing" | "cellpadding"
            | "rowspan" | "colspan" | "span" | "scope" | "headers" | "summary" | "frame"
            | "rules" | "nowrap" | "face" | "size" | "color" | "start" | "reversed" | "type"
            | "value" | "compact" | "hspace" | "vspace" | "clear" | "noshade" => raw.to_owned(),
            key if key.starts_with("aria-") => raw.to_owned(),
            _ => continue,
        };
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        escape(out, &value);
        out.push('"');
    }
}

fn write_alt_attributes(
    out: &mut String,
    attrs: &[Attribute],
    images: &Images,
    theme: &ThemeCollector,
) {
    for attr in attrs {
        if attr.name.ns != ns!() {
            continue;
        }
        let key = attr.name.local.as_ref();
        let raw = attr.value.as_ref();
        let value = match key {
            "style" => {
                let cleaned = css::alt_declarations(raw, images, theme);
                if cleaned.is_empty() {
                    continue;
                }
                cleaned
            }
            "class" | "id" | "dir" | "lang" | "title" | "role" | "hidden" => raw.to_owned(),
            key if key.starts_with("aria-") => raw.to_owned(),
            _ => continue,
        };
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        escape(out, &value);
        out.push('"');
    }
}

fn write_image(out: &mut String, attrs: &[Attribute], images: &Images, theme: &ThemeCollector) {
    let attribute = |key: &str| {
        attrs
            .iter()
            .find(|a| a.name.ns == ns!() && a.name.local.as_ref() == key)
            .map(|a| a.value.as_ref())
    };
    let src = attribute("src").and_then(|raw| images.resolve(raw));
    if src.is_none()
        && let Some(alt) = attribute("alt").filter(|alt| !alt.trim().is_empty())
    {
        // Keep the alternative text visible when its image is blocked without inheriting fixed image box dimensions.
        out.push_str("<span");
        write_alt_attributes(out, attrs, images, theme);
        out.push('>');
        escape(out, alt);
        out.push_str("</span>");
        return;
    }
    out.push_str("<img");
    if let Some(src) = src {
        out.push_str(" src=\"");
        escape(out, &src);
        out.push('"');
    }
    attributes(out, "img", attrs, images, theme);
    out.push('>');
}

fn write(
    node: &Handle,
    out: &mut String,
    images: &Images,
    links: &mut LinkTargets<'_>,
    theme: &ThemeCollector,
    depth: usize,
) {
    if depth > 256 {
        return;
    }
    match &node.data {
        NodeData::Document => {}
        NodeData::Text { contents } => {
            escape(out, &contents.borrow());
            return;
        }
        NodeData::Element { name, attrs, .. } if name.ns == ns!(html) => {
            let tag = name.local.as_ref();
            if tag == "meta" {
                inspect_meta_theme(&attrs.borrow(), theme);
                return;
            }
            if !keep_element(tag) {
                return;
            }
            if tag == "img" {
                write_image(out, &attrs.borrow(), images, theme);
                return;
            }
            out.push('<');
            out.push_str(tag);
            if tag == "a"
                && let Some(base) = links.base
                && let Some(index) = links.register(&attrs.borrow())
            {
                out.push_str(" href=\"");
                escape(out, base.as_str());
                out.push_str(&index.to_string());
                out.push('"');
            }
            attributes(out, tag, &attrs.borrow(), images, theme);
            out.push('>');
            if tag == "head" {
                head(out);
            }
            if tag == "style" {
                let mut raw = String::new();
                for child in node.children.borrow().iter() {
                    if let NodeData::Text { contents } = &child.data {
                        raw.push_str(&contents.borrow());
                    }
                }
                out.push_str(&css::stylesheet(&raw, images, theme).replace("</", "\\3c /"));
                out.push_str("</style>");
                return;
            }
            if matches!(tag, "br" | "col" | "hr" | "wbr") {
                return;
            }
            for child in node.children.borrow().iter() {
                write(child, out, images, links, theme, depth + 1);
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
            return;
        }
        _ => return,
    }
    for child in node.children.borrow().iter() {
        write(child, out, images, links, theme, depth + 1);
    }
}

#[derive(Default)]
struct LinkTargets<'a> {
    base: Option<&'a Url>,
    destinations: Vec<String>,
    indices: HashMap<String, usize>,
}

impl LinkTargets<'_> {
    fn register(&mut self, attrs: &[Attribute]) -> Option<usize> {
        let href = attrs
            .iter()
            .find(|a| a.name.ns == ns!() && a.name.local.as_ref() == "href")?;
        let url = Url::parse(&href.value).ok()?;
        if !matches!(url.scheme(), "http" | "https" | "mailto") {
            return None;
        }
        match self.indices.entry(url.into()) {
            Entry::Occupied(entry) => Some(*entry.get()),
            Entry::Vacant(entry) => {
                let index = self.destinations.len();
                self.destinations.push(entry.key().clone());
                entry.insert(index);
                Some(index)
            }
        }
    }
}

pub(super) fn hosts(root: &Handle) -> Vec<String> {
    let mut hosts = std::collections::BTreeSet::new();
    let mut stack = vec![(root.clone(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > 256 {
            continue;
        }
        if let NodeData::Element { name, attrs, .. } = &node.data {
            if name.ns != ns!(html) || !keep_element(name.local.as_ref()) {
                continue;
            }
            if name.local.as_ref() == "img" {
                if let Some(url) = attrs
                    .borrow()
                    .iter()
                    .find(|a| a.name.ns == ns!() && a.name.local.as_ref() == "src")
                    .and_then(|a| Images::remote_url(&a.value))
                {
                    hosts.insert(url.origin().ascii_serialization());
                }
                continue;
            }
        }
        stack.extend(
            node.children
                .borrow()
                .iter()
                .map(|n| (n.clone(), depth + 1)),
        );
    }
    hosts.into_iter().collect()
}

pub(super) fn links(root: &Handle) -> Vec<String> {
    let mut targets = LinkTargets::default();
    let mut stack = vec![(root.clone(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > 256 {
            continue;
        }
        if let NodeData::Element { name, attrs, .. } = &node.data {
            if name.ns != ns!(html) || !keep_element(name.local.as_ref()) {
                continue;
            }
            if name.local.as_ref() == "a" {
                targets.register(&attrs.borrow());
            }
        }
        stack.extend(
            node.children
                .borrow()
                .iter()
                .rev()
                .map(|child| (child.clone(), depth + 1)),
        );
    }
    targets.destinations
}
