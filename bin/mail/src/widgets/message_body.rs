use std::collections::HashMap;

use gds::i18n::text_untracked as text;
use zgui::prelude::*;
use zgui_image::ImageBytes;
use zgui_ui::TextareaProps;

use crate::entities::message::{Align, Cell, Document, Group, Message, Node};

impl Align {
    fn css(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
}

impl Group {
    fn class(self) -> &'static str {
        match self {
            Self::Block => "mail-block",
            Self::Paragraph => "mail-p",
            Self::Heading => "mail-heading",
            Self::Quote => "mail-quote",
            Self::Pre => "mail-code",
            Self::Inline => "mail-inline",
            Self::ListItem => "mail-item",
        }
    }
}

struct Renderer<'a, F> {
    images: &'a HashMap<String, ImageBytes>,
    open_link: F,
}

impl<F: Fn(&str) + Copy + 'static> Renderer<'_, F> {
    fn children(&self, nodes: &[Node]) -> Vec<AnyView> {
        nodes.iter().map(|node| self.node(node)).collect()
    }

    fn node(&self, node: &Node) -> AnyView {
        match node {
            Node::Break => AnyView::new(view! { text(class = "mail-break") { "\n" } }),
            Node::Text(value) => {
                let value = value.clone();
                AnyView::new(view! { text(class = "mail-run") {{value}} })
            }
            Node::Group(kind, style, nodes) => {
                let children = self.children(nodes);
                let class = kind.class();
                let bold = style.bold;
                let align = style.align.css();
                AnyView::new(view! {
                    box(class = class, class:mail-bold = bold, style:text-align = align) {{children}}
                })
            }
            Node::Link(url, nodes) => {
                let href = url.to_string();
                let keyboard_href = href.clone();
                let open_link = self.open_link;
                let children = if nodes.is_empty() {
                    let label = href.clone();
                    vec![AnyView::new(view! { text(class = "mail-run") {{label}} })]
                } else {
                    self.children(nodes)
                };
                AnyView::new(view! {
                    box(class = "mail-inline mail-link", tabindex = Focus::Sequential,
                        a11y:role = zgui::vocab::Role::Link, a11y:label = url.to_string(),
                        on:click = move |_| open_link(&href),
                        on:key_down = move |event: &mut EventCx<'_, events::KeyDown>| {
                            if event.key == Key::Named(NamedKey::Enter) && event.modifiers.is_empty() {
                                event.prevent_default();
                                open_link(&keyboard_href);
                            }
                        }) {{children}}
                })
            }
            Node::Image { source, alt } => self.image(source, alt),
            Node::Table { columns, cells } => self.table(*columns, cells),
        }
    }

    fn image(&self, source: &str, alt: &str) -> AnyView {
        let id = source
            .split_once(':')
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("cid"))
            .and_then(|(_, id)| percent_encoding::percent_decode_str(id).decode_utf8().ok());
        let label = if alt.is_empty() {
            text("mail-image")
        } else {
            alt.to_owned()
        };
        if let Some(bytes) = id.and_then(|id| self.images.get(id.as_ref())) {
            let src = bytes.url();
            AnyView::new(view! { image(class = "mail-image", src = Some(src), a11y:label = label) })
        } else {
            let caption = format!("{} · {label}", text("mail-blocked"));
            AnyView::new(view! { text(class = "mail-placeholder") {{caption}} })
        }
    }

    fn table(&self, columns: usize, cells: &[Cell]) -> AnyView {
        let tracks = format!("repeat({columns}, minmax(0px, 1fr))");
        let min_width = format!("{}px", columns * 88);
        let cells: Vec<_> = cells.iter().map(|cell| {
            let column = format!("{} / span {}", cell.x + 1, cell.width);
            let row = format!("{} / span {}", cell.y + 1, cell.height);
            let children = self.children(&cell.nodes);
            let align = cell.style.align.css();
            let bold = cell.header || cell.style.bold;
            let role = if cell.header {zgui::vocab::Role::ColumnHeader} else {zgui::vocab::Role::Cell};
            view! {
                box(class = "mail-cell", class:mail-bold = bold, a11y:role = role,
                    style:grid-column = column, style:grid-row = row, style:text-align = align) {{children}}
            }
        }).collect();
        AnyView::new(view! {
            box(class = "mail-table-scroll") {
                box(class = "mail-table", a11y:role = zgui::vocab::Role::Table,
                    style:grid-template-columns = tracks, style:min-width = min_width) {{cells}}
            }
        })
    }
}

pub(crate) fn simplified(message: &Message, open_link: impl Fn(&str) + Copy + 'static) -> AnyView {
    if let Some(Document(nodes)) = &message.html {
        let children = Renderer {
            images: &message.images,
            open_link,
        }
        .children(nodes);
        AnyView::new(view! { column(class = "mail-body") {{children}} })
    } else {
        plain(message)
    }
}

pub(crate) fn plain(message: &Message) -> AnyView {
    let value = message.text.clone();
    let label = text(if message.has_plain_part {
        "mail-plain-part"
    } else {
        "mail-extracted"
    });
    AnyView::new(view! {
        column(class = "mail-plain") {
            text(class = "mail-status") {{label}}
            Textarea(class = "mail-editor", default_value = Some(value), read_only = true,
                label = text("mail-text-label"))
        }
    })
}
