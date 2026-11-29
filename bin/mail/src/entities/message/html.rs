use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::fmt::Write;
use url::Url;

pub struct Document(pub Vec<Node>);

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Default)]
pub struct Style {
    pub align: Align,
    pub bold: bool,
    hidden: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Group {
    Block,
    Paragraph,
    Heading,
    Quote,
    Pre,
    ListItem,
    Inline,
}

pub enum Node {
    Break,
    Text(String),
    Group(Group, Style, Vec<Node>),
    Link(Url, Vec<Node>),
    Image { source: String, alt: String },
    Table { columns: usize, cells: Vec<Cell> },
}

pub struct Cell {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub header: bool,
    pub style: Style,
    pub nodes: Vec<Node>,
}

struct Rule {
    selector: String,
    declarations: String,
}

fn tag(handle: &Handle) -> &str {
    match &handle.data {
        NodeData::Element { name, .. } => &name.local,
        _ => "",
    }
}

fn attr(handle: &Handle, key: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &handle.data else {
        return None;
    };
    attrs
        .borrow()
        .iter()
        .find(|a| a.name.local.as_ref() == key)
        .map(|a| a.value.to_string())
}

fn declarations(s: &mut Style, input: &str) {
    for d in input.split(';') {
        let Some((key, value)) = d.split_once(':') else {
            continue;
        };
        let value = value.trim().to_ascii_lowercase();
        match key.trim().to_ascii_lowercase().as_str() {
            "text-align" => {
                s.align = match value.as_str() {
                    "right" | "end" => Align::Right,
                    "center" => Align::Center,
                    _ => Align::Left,
                }
            }
            "font-weight" => {
                s.bold = matches!(value.as_str(), "bold" | "600" | "700" | "800" | "900")
            }
            "display" if value == "none" => s.hidden = true,
            _ => {}
        }
    }
}

fn collect_rules(h: &Handle, out: &mut Vec<Rule>, depth: usize) {
    if depth > 96 {
        return;
    }
    if tag(h) == "style" {
        for child in h.children.borrow().iter() {
            if let NodeData::Text { contents } = &child.data {
                for rule in contents.borrow().split('}') {
                    if let Some((selectors, decls)) = rule.split_once('{') {
                        for selector in selectors.split(',').map(str::trim) {
                            out.push(Rule {
                                selector: selector.into(),
                                declarations: decls.into(),
                            });
                        }
                    }
                }
            }
        }
    } else {
        for child in h.children.borrow().iter() {
            collect_rules(child, out, depth + 1);
        }
    }
}

fn style(h: &Handle, rules: &[Rule]) -> Style {
    let mut style = Style::default();
    if let Some(align) = attr(h, "align") {
        declarations(&mut style, &format!("text-align:{align}"));
    }
    let classes = attr(h, "class").unwrap_or_default();
    let matches = |r: &Rule| {
        r.selector
            .strip_prefix('.')
            .is_some_and(|c| classes.split_ascii_whitespace().any(|s| s == c))
    };
    for r in rules
        .iter()
        .filter(|r| r.selector == tag(h))
        .chain(rules.iter().filter(|r| matches(r)))
    {
        declarations(&mut style, &r.declarations);
    }
    if let Some(inline) = attr(h, "style") {
        declarations(&mut style, &inline);
    }
    style.bold |= matches!(tag(h), "strong" | "b");
    style.hidden |= attr(h, "hidden").is_some();
    style
}

fn children(h: &Handle, rules: &[Rule], depth: usize, pre: bool) -> Vec<Node> {
    h.children
        .borrow()
        .iter()
        .filter_map(|n| node(n, rules, depth + 1, pre))
        .collect()
}

fn node(h: &Handle, rules: &[Rule], depth: usize, pre: bool) -> Option<Node> {
    if depth > 96 {
        return None;
    }
    if let NodeData::Text { contents } = &h.data {
        let text = contents.borrow();
        if text.trim().is_empty() && !pre && text.contains('\n') {
            return None;
        }
        return Some(Node::Text(text.to_string()));
    }
    let name = tag(h);
    if !matches!(h.data, NodeData::Document | NodeData::Element { .. })
        || matches!(
            name,
            "head"
                | "style"
                | "script"
                | "template"
                | "iframe"
                | "object"
                | "embed"
                | "svg"
                | "math"
                | "input"
                | "button"
                | "select"
                | "textarea"
                | "video"
                | "audio"
                | "link"
                | "meta"
        )
    {
        return None;
    }
    let st = style(h, rules);
    if st.hidden {
        return None;
    }
    match name {
        "img" => {
            return Some(Node::Image {
                source: attr(h, "src").unwrap_or_default(),
                alt: attr(h, "alt").unwrap_or_default(),
            });
        }
        "br" => return Some(Node::Break),
        "table" if attr(h, "role").as_deref() != Some("presentation") => {
            return Some(table(h, rules, depth));
        }
        _ => {}
    }
    let nested = children(h, rules, depth, pre || name == "pre");
    if name == "a"
        && let Some(url) = attr(h, "href").and_then(|u| Url::parse(&u).ok())
        && matches!(url.scheme(), "https" | "http" | "mailto")
    {
        return Some(Node::Link(url, nested));
    }
    let group = match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Group::Heading,
        "p" => Group::Paragraph,
        "li" => Group::ListItem,
        "blockquote" => Group::Quote,
        "pre" => Group::Pre,
        "span" | "a" | "b" | "strong" | "i" | "em" | "code" | "small" | "u" | "font" => {
            Group::Inline
        }
        _ => Group::Block,
    };
    Some(Node::Group(group, st, nested))
}

fn table(h: &Handle, rules: &[Rule], depth: usize) -> Node {
    let mut rows = Vec::new();
    for section in h.children.borrow().iter() {
        if style(section, rules).hidden {
            continue;
        }
        match tag(section) {
            "tr" => rows.push(section.clone()),
            "thead" | "tbody" | "tfoot" => rows.extend(
                section
                    .children
                    .borrow()
                    .iter()
                    .filter(|e| tag(e) == "tr")
                    .cloned(),
            ),
            _ => {}
        }
    }
    let mut occupied_until = Vec::<usize>::new();
    let mut cells = Vec::new();
    for (y, row) in rows
        .into_iter()
        .filter(|r| !style(r, rules).hidden)
        .enumerate()
    {
        let mut x = 0;
        for cell in row
            .children
            .borrow()
            .iter()
            .filter(|c| matches!(tag(c), "th" | "td"))
        {
            let st = style(cell, rules);
            if st.hidden {
                continue;
            }
            let span = |name| {
                attr(cell, name)
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 64)
            };
            let width = span("colspan");
            let height = span("rowspan");
            while (x..x + width).any(|i| occupied_until.get(i).is_some_and(|end| *end > y)) {
                x += 1;
            }
            if occupied_until.len() < x + width {
                occupied_until.resize(x + width, 0);
            }
            occupied_until[x..x + width].fill(y + height);
            cells.push(Cell {
                x,
                y,
                width,
                height,
                header: tag(cell) == "th",
                style: st,
                nodes: children(cell, rules, depth, false),
            });
            x += width;
        }
    }
    Node::Table {
        columns: occupied_until.len().max(1),
        cells,
    }
}

impl Document {
    pub fn parse(html: &str) -> Self {
        let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
        let mut rules = Vec::new();
        collect_rules(&dom.document, &mut rules, 0);
        Self(children(&dom.document, &rules, 0, false))
    }

    pub fn plain(&self) -> String {
        let mut out = String::new();
        plain(&self.0, &mut out, false);
        out.trim().to_owned()
    }
}

fn plain(nodes: &[Node], out: &mut String, pre: bool) {
    for n in nodes {
        match n {
            Node::Break => out.push('\n'),
            Node::Text(t) if pre => out.push_str(t),
            Node::Text(t) => {
                for ch in t.chars() {
                    if !ch.is_ascii_whitespace() {
                        out.push(ch);
                    } else if !out.ends_with(char::is_whitespace) {
                        out.push(' ');
                    }
                }
            }
            Node::Image { alt, .. } => out.push_str(alt),
            Node::Group(Group::Quote, _, ns) => {
                let mut quoted = String::new();
                plain(ns, &mut quoted, pre);
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                for line in quoted.lines() {
                    let _ = writeln!(out, "> {line}");
                }
            }
            Node::Group(kind, _, ns) => {
                plain(ns, out, pre || *kind == Group::Pre);
                if *kind != Group::Inline && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Node::Link(url, ns) => {
                plain(ns, out, pre);
                let _ = write!(out, " <{url}>");
            }
            Node::Table { cells, .. } => {
                let mut y = 0;
                for c in cells {
                    if c.y != y {
                        out.push('\n');
                        y = c.y;
                    } else if c.x > 0 {
                        out.push('\t');
                    }
                    plain(&c.nodes, out, pre);
                }
                out.push('\n');
            }
        }
    }
}

pub(crate) fn caption(nodes: &[Node], value: &mut String) {
    for node in nodes {
        match node {
            Node::Text(label) => value.push_str(label),
            Node::Image { alt, .. } => value.push_str(alt),
            Node::Group(_, _, children) | Node::Link(_, children) => caption(children, value),
            Node::Break => value.push(' '),
            Node::Table { cells, .. } => {
                for cell in cells {
                    caption(&cell.nodes, value);
                    value.push(' ');
                }
            }
        }
    }
}
