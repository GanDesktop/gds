mod marks;
mod passages;
pub(crate) use marks::Marks;
pub(crate) use passages::read_passages;
use std::{collections::HashMap, sync::Arc};

use gds::i18n::text_untracked as text;
use zgui::prelude::*;
use zgui_image::ImageBytes;
use zgui_ui::TextareaProps;

use crate::entities::message::{Align, Cell, Document, Group, Message, Node, caption};

fn image_id(source: &str) -> Option<std::borrow::Cow<'_, str>> {
    let (scheme, id) = source.split_once(':')?;
    scheme
        .eq_ignore_ascii_case("cid")
        .then(|| percent_encoding::percent_decode_str(id).decode_utf8().ok())
        .flatten()
}

fn image_label(alt: &str) -> String {
    if alt.is_empty() {
        text("mail-image")
    } else {
        alt.to_owned()
    }
}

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
    picture: zgui::reactive::UnsyncCallback<(String, Arc<[u8]>)>,
    marks: &'a Marks,
}

impl<F: Fn(&str) + Copy + 'static> Renderer<'_, F> {
    fn children(&self, nodes: &[Node], linked: bool) -> Vec<AnyView> {
        nodes.iter().map(|node| self.node(node, linked)).collect()
    }

    fn node(&self, node: &Node, linked: bool) -> AnyView {
        match node {
            Node::Break => AnyView::new(view! { text(class = "mail-break") { "\n" } }),
            Node::Text(value) => self.marks.run(value),
            Node::Group(kind, style, nodes) => {
                let start = self.marks.position();
                let children = self.children(nodes, linked);
                let anchor = (!matches!(kind, Group::Inline))
                    .then(|| self.marks.anchor(start))
                    .flatten();
                let class = kind.class();
                let bold = style.bold;
                let align = style.align.css();
                AnyView::new(view! {
                    box(class = class, class:mail-bold = bold, style:text-align = align) {{anchor}{children}}
                })
            }
            Node::Link(url, nodes) => {
                let href = url.to_string();
                let mut name = String::new();
                caption(nodes, &mut name);
                let name = match name.trim() {
                    "" => href.clone(),
                    name if name == href => href.clone(),
                    name => gds::t_untracked!(
                        "mail-read-destination",
                        name = name,
                        destination = href.as_str()
                    ),
                };
                let keyboard_href = href.clone();
                let open_link = self.open_link;
                let children = if nodes.is_empty() {
                    vec![self.marks.run(&href)]
                } else {
                    self.children(nodes, true)
                };
                AnyView::new(view! {
                    box(class = "mail-inline mail-link", tabindex = Focus::Sequential,
                        a11y:role = zgui::vocab::Role::Link, a11y:label = name,
                        on:click = move |_| open_link(&href),
                        on:key_down = move |event: &mut EventCx<'_, events::KeyDown>| {
                            if event.key == Key::Named(NamedKey::Enter) && event.modifiers.is_empty() {
                                event.prevent_default();
                                event.stop_propagation();
                                open_link(&keyboard_href);
                            }
                        }) {{children}}
                })
            }
            Node::Image { source, alt } => self.image(source, alt, linked),
            Node::Table { columns, cells } => self.table(*columns, cells, linked),
        }
    }

    fn image(&self, source: &str, alt: &str, linked: bool) -> AnyView {
        let id = image_id(source);

        let label = image_label(alt);
        if let Some(bytes) = id.and_then(|id| self.images.get(id.as_ref())) {
            let src = bytes.url();
            if linked {
                return AnyView::new(
                    view! {image(class="mail-image",src=Some(src),a11y:label=label)},
                );
            }
            let picture = self.picture;
            let url = src.clone();
            let name = label.clone();
            let open = move || {
                if let Some(bytes) = zgui_image::bytes_for_url(&url) {
                    picture.run((name.clone(), Arc::from(bytes.as_slice())));
                }
            };
            let open_key = open.clone();
            AnyView::new(
                view! { box(class="mail-picture-button",tabindex=Focus::Sequential,
                a11y:role=zgui::vocab::Role::Button,a11y:label=label.clone(),
                on:click=move |ev:&mut EventCx<'_,events::Click>|{ev.stop_propagation();open();},
                on:key_down=move |ev:&mut EventCx<'_,events::KeyDown>|{
                    if ev.key==Key::Named(NamedKey::Enter) || ev.key.as_str()==Some(" ") {
                        ev.prevent_default(); ev.stop_propagation(); open_key();
                    }
                }) { image(class = "mail-image", src = Some(src), a11y:label = label) } },
            )
        } else {
            let caption = format!("{} · {label}", text("mail-blocked"));
            let label = self.marks.run(&caption);
            AnyView::new(view! { box(class = "mail-placeholder") {{label}} })
        }
    }

    fn table(&self, columns: usize, cells: &[Cell], linked: bool) -> AnyView {
        let tracks = format!("repeat({columns}, minmax(0px, 1fr))");
        let min_width = format!("{}px", columns * 88);
        let cells: Vec<_> = cells.iter().map(|cell| {
            let column = format!("{} / span {}", cell.x + 1, cell.width);
            let row = format!("{} / span {}", cell.y + 1, cell.height);
            let start=self.marks.position();
            let children = self.children(&cell.nodes,linked);
            let anchor=self.marks.anchor(start);
            let align = cell.style.align.css();
            let bold = cell.header || cell.style.bold;
            let role = if cell.header {zgui::vocab::Role::ColumnHeader} else {zgui::vocab::Role::Cell};
            view! {
                box(class = "mail-cell", class:mail-bold = bold, a11y:role = role,
                    style:grid-column = column, style:grid-row = row, style:text-align = align) {{anchor}{children}}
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

pub(crate) fn simplified(
    message: &Message,
    marks: &Marks,
    picture: zgui::reactive::UnsyncCallback<(String, Arc<[u8]>)>,
    open_link: impl Fn(&str) + Copy + 'static,
) -> AnyView {
    if let Some(Document(nodes)) = &message.html {
        marks.index_document(nodes, |source, alt| {
            let visible =
                image_id(source).is_some_and(|id| message.images.contains_key(id.as_ref()));
            (!visible).then(|| format!("{} · {}", text("mail-blocked"), image_label(alt)))
        });
        let children = Renderer {
            images: &message.images,
            open_link,
            picture,
            marks,
        }
        .children(nodes, false);
        AnyView::new(view! { column(class = "mail-body") {{children}} })
    } else {
        plain(message, marks)
    }
}

pub(crate) fn plain(message: &Message, marks: &Marks) -> AnyView {
    let value = message.text.clone();
    let label = text(if message.has_plain_part {
        "mail-plain-part"
    } else {
        "mail-extracted"
    });
    if marks.active() {
        let body = marks.plain_body(&value);
        return AnyView::new(view! {column(class="mail-plain") {
            text(class="mail-status") {{label}}
            box(class="mail-plain-find-text") {{body}}
        }});
    }
    AnyView::new(view! {
        column(class = "mail-plain") {
            text(class = "mail-status") {{label}}
            Textarea(class = "mail-editor", default_value = Some(value), read_only = true,
                label = text("mail-text-label"))
        }
    })
}
