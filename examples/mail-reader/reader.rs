use std::collections::HashMap;

use gds::{
    i18n::text_untracked as text,
    ui::button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::prelude::*;
use zgui_image::ImageBytes;
use zgui_ui::TextareaProps;

use crate::{
    html::{Align, Cell, Document, Group, Node},
    mailbox::Mailbox,
    message::Message,
};

pub(super) type LinkTarget = RwSignal<Option<String>>;

pub(super) fn copy(value: String, status: RwSignal<String>) {
    if let Some(clipboard) = try_use_clipboard() {
        clipboard.set_text(ClipboardKind::Standard, value);
        status.set(text("mail-copied"));
    } else {
        status.set(text("mail-clipboard-error"));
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

struct Renderer<'a> {
    images: &'a HashMap<String, ImageBytes>,
    mail: Mailbox,
}

impl Renderer<'_> {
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
                let mail = self.mail;
                let children = if nodes.is_empty() {
                    let label = href.clone();
                    vec![AnyView::new(view! { text(class = "mail-run") {{label}} })]
                } else {
                    self.children(nodes)
                };
                AnyView::new(view! {
                    box(class = "mail-inline mail-link", tabindex = Focus::Sequential,
                        a11y:role = zgui::vocab::Role::Link, a11y:label = url.to_string(),
                        on:click = move |_| mail.open_link(&href),
                        on:key_down = move |event: &mut EventCx<'_, events::KeyDown>| {
                            if event.key == Key::Named(NamedKey::Enter) && event.modifiers.is_empty() {
                                event.prevent_default();
                                mail.open_link(&keyboard_href);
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

pub(super) fn simplified(message: &Message, mail: Mailbox) -> AnyView {
    if let Some(Document(nodes)) = &message.html {
        let children = Renderer {
            images: &message.images,
            mail,
        }
        .children(nodes);
        AnyView::new(view! { column(class = "mail-body") {{children}} })
    } else {
        plain(message)
    }
}

pub(super) fn plain(message: &Message) -> AnyView {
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

pub(super) fn link_bar(mail: Mailbox, target: LinkTarget, url: String) -> impl IntoView {
    let opening = url.clone();
    let copying = url.clone();
    view! {
        row(class = "mail-target") {
            text(class = "mail-url") {{url}}
            Button(size = ButtonSize::Sm, on:click = move |_| {target.set(None); mail.open_link(&opening)}) {
                {text("mail-open")}
            }
            Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                on:click = move |_| copy(copying.clone(), mail.status)) {{text("mail-copy-link")}}
            Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                on:click = move |_| target.set(None)) {{text("mail-close")}}
        }
    }
}
