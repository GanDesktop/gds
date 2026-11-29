use std::{collections::HashMap, rc::Rc};

use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        FrameProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        notifications::NotificationHostProps,
    },
};
use zgui::prelude::*;
use zgui_image::ImageBytes;
use zgui_ui::TextareaProps;

use crate::{
    html::{Align, Cell, Document, Group, Node},
    message::Message,
};

type LinkTarget = RwSignal<Option<String>>;

fn copy(value: String, status: RwSignal<String>) {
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
    target: LinkTarget,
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
                let target = self.target;
                let children = if nodes.is_empty() {
                    let label = href.clone();
                    vec![AnyView::new(view! { text(class = "mail-run") {{label}} })]
                } else {
                    self.children(nodes)
                };
                AnyView::new(view! {
                    box(class = "mail-inline mail-link", tabindex = Focus::Sequential,
                        a11y:role = zgui::vocab::Role::Link, a11y:label = url.to_string(),
                        on:click = move |_| target.set(Some(href.clone())),
                        on:key_down = move |event: &mut EventCx<'_, events::KeyDown>| {
                            if event.key == Key::Named(NamedKey::Enter) && event.modifiers.is_empty() {
                                event.prevent_default();
                                target.set(Some(keyboard_href.clone()));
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

#[derive(Clone, Copy)]
struct Controls {
    selected: RwSignal<usize>,
    narrow: RwSignal<bool>,
    dark: RwSignal<bool>,
    plain: RwSignal<bool>,
    status: RwSignal<String>,
    target: LinkTarget,
}

impl Controls {
    fn select(self, index: usize) {
        self.selected.set(index);
        self.target.set(None);
        self.status.set(String::new());
    }

    fn toggle_theme(self) {
        let next = !self.dark.get_untracked();
        match Gds::current()
            .appearance()
            .theme()
            .apply(&crate::theme(next))
        {
            Ok(_) => self.dark.set(next),
            Err(error) => self.status.set(error.to_string()),
        }
    }

    fn toolbar(self, messages: Rc<Vec<Message>>) -> impl IntoView {
        view! {
            row(class = "mail-toolbar") {
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline,
                    on:click = move |_| self.narrow.update(|n| *n = !*n)) {
                    {move || text(if self.narrow.get() { "mail-wide" } else { "mail-narrow" })}
                }
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline,
                    on:click = move |_| self.toggle_theme()) {
                    {move || text(if self.dark.get() { "mail-light" } else { "mail-dark" })}
                }
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, on:click = move |_| {
                    self.plain.update(|p| *p = !*p);
                    self.target.set(None);
                }) {{move || text(if self.plain.get() { "mail-html" } else { "mail-text" })}}
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| {
                    let msg = &messages[self.selected.get_untracked()];
                    let content = match (&msg.html, self.plain.get_untracked()) {
                        (Some(html), false) => html.plain(),
                        _ => msg.text.clone(),
                    };
                    copy(content, self.status);
                }) {{text("mail-copy")}}
                text(class = "mail-status") {{move || self.status.get()}}
            }
        }
    }

    fn link_bar(self, url: String) -> impl IntoView {
        let opening = url.clone();
        let copying = url.clone();
        view! {
            row(class = "mail-target") {
                text(class = "mail-url") {{url}}
                Button(size = ButtonSize::Sm, on:click = move |_| Gds::current().ui().open_url(opening.clone())) {
                    {text("mail-open")}
                }
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                    on:click = move |_| copy(copying.clone(), self.status)) {{text("mail-copy-link")}}
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                    on:click = move |_| self.target.set(None)) {{text("mail-close")}}
            }
        }
    }
}

pub fn workspace(messages: Rc<Vec<Message>>) -> AnyView {
    let ui = Controls {
        selected: RwSignal::new(0),
        narrow: RwSignal::new(false),
        dark: RwSignal::new(false),
        plain: RwSignal::new(false),
        status: RwSignal::new(String::new()),
        target: RwSignal::new(None),
    };
    let nav: Vec<_> = messages
        .iter()
        .enumerate()
        .map(|(index, msg)| {
            let name = subject(msg);
            AnyView::new(view! {
                Button(class = "mail-tab", class:mail-current = move || ui.selected.get() == index,
                    size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                    on:click = move |_| ui.select(index)) {{name}}
            })
        })
        .collect();
    let toolbar = ui.toolbar(Rc::clone(&messages));
    AnyView::new(view! {
        Frame(without_sidebar = true) {
            NotificationHost {
                column(class = "mail-app") {
                    column(class = "mail-top") {
                        text(class = "mail-brand") {{text("mail-title")}}
                        row(class = "mail-nav", a11y:label = text("mail-inbox")) {{nav}}
                    }
                    {toolbar}
                    {move || ui.target.get().map(|url| AnyView::new(ui.link_bar(url)))}
                    for key in move || [(ui.selected.get(), ui.plain.get())], key = |k: &(usize, bool)| *k {
                        {message_page(&messages[key.0], key.1, ui)}
                    }
                }
            }
        }
    })
}

fn subject(message: &Message) -> String {
    if message.subject.is_empty() {
        text("mail-no-subject")
    } else {
        message.subject.clone()
    }
}

fn message_page(message: &Message, plain: bool, ui: Controls) -> AnyView {
    let subject = subject(message);
    let sender = message.from.clone();
    let body = if let Some(Document(nodes)) = &message.html
        && !plain
    {
        let renderer = Renderer {
            images: &message.images,
            target: ui.target,
        };
        let children = renderer.children(nodes);
        AnyView::new(view! { column(class = "mail-body") {{children}} })
    } else {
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
    };
    AnyView::new(view! {
        column(class = "mail-scroll") {
            column(class = "mail-page", class:mail-narrow = move || ui.narrow.get()) {
                text(class = "mail-subject") {{subject}}
                text(class = "mail-sender") {{sender}}
                {body}
            }
        }
    })
}
