use anyhow::{Result, anyhow};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        FrameProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        notifications::NotificationHostProps,
    },
};
use std::{rc::Rc, sync::Arc};
use url::Url;
use zgui::{
    prelude::*,
    reactive::{Memo, StoredValue},
};

use crate::{
    compose::Draft, engine::Renderer, message::Message, presentation, reader, transport,
    webview::MailWebViewProps,
};

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Mode {
    Original,
    Simple,
    Text,
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
struct PageKey {
    revision: u64,
    index: usize,
    remote: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Mailbox {
    pub renderer: StoredValue<Renderer, LocalStorage>,
    messages: RwSignal<Rc<Vec<Message>>, LocalStorage>,
    revision: RwSignal<u64>,
    selected: RwSignal<usize>,
    mode: RwSignal<Mode>,
    narrow: RwSignal<bool>,
    remote: RwSignal<bool>,
    dark: RwSignal<bool>,
    links: RwSignal<bool>,
    target: reader::LinkTarget,
    fetching: RwSignal<bool>,
    pub status: RwSignal<String>,
    draft: Draft,
}

impl Mailbox {
    fn new(messages: Rc<Vec<Message>>, renderer: Renderer) -> Self {
        Self {
            renderer: StoredValue::new_local(renderer),
            messages: RwSignal::new_local(messages),
            revision: RwSignal::new(0),
            selected: RwSignal::new(0),
            mode: RwSignal::new(Mode::Original),
            narrow: RwSignal::new(false),
            remote: RwSignal::new(false),
            dark: RwSignal::new(false),
            links: RwSignal::new(false),
            target: RwSignal::new(None),
            fetching: RwSignal::new(false),
            status: RwSignal::new(String::new()),
            draft: Draft::new(),
        }
    }

    pub fn run_blocking<T: Send + 'static>(
        self,
        name: &str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        done: impl FnOnce(Result<T>) + 'static,
    ) {
        let task = Gds::current()
            .tasks()
            .scope()
            .spawn_blocking_named(name, work);
        Gds::current().with(|| {
            drop(zgui::task::spawn_local(async move {
                done(
                    task.await
                        .map_err(|e| anyhow!(e.to_string()))
                        .and_then(|r| r),
                );
            }));
        });
    }

    fn select(self, index: usize) {
        self.remote.set(false);
        self.links.set(false);
        self.target.set(None);
        self.selected.set(index);
        self.status.set(String::new());
    }

    fn receive(self) {
        if self.fetching.get_untracked() {
            return;
        }
        if !transport::incoming_configured() {
            self.status.set(text("mail-config-imap"));
            return;
        }
        self.fetching.set(true);
        self.status.set(text("mail-receiving"));
        self.run_blocking(
            "Read IMAP inbox",
            || {
                let inbox = transport::fetch_inbox()?;
                let mut skipped = inbox.skipped;
                let mut messages = Vec::with_capacity(inbox.messages.len());
                for bytes in inbox.messages {
                    match Message::parse(&bytes) {
                        Ok(message) => messages.push(message),
                        Err(_) => skipped += 1,
                    }
                }
                Ok((messages, skipped))
            },
            move |result| {
                self.fetching.set(false);
                match result {
                    Err(error) => self.status.set(error.to_string()),
                    Ok((messages, skipped)) => {
                        let old = self.messages.get_untracked();
                        let index = old
                            .get(self.selected.get_untracked())
                            .and_then(|current| messages.iter().position(|m| m.raw == current.raw))
                            .unwrap_or(0);
                        let count = messages.len();
                        self.select(index);
                        self.messages.set(Rc::new(messages));
                        self.revision.update(|n| *n += 1);
                        let mut status = format!("{} · {count}", text("mail-received"));
                        if skipped != 0 {
                            status.push_str(&format!(" · {} {skipped}", text("mail-skipped")));
                        }
                        self.status.set(status);
                    }
                }
            },
        );
    }

    fn toggle_theme(self) {
        let next = !self.dark.get_untracked();
        match Gds::current()
            .appearance()
            .theme()
            .apply(&crate::theme(next))
        {
            Ok(_) => self.dark.set(next),
            Err(e) => self.status.set(e.to_string()),
        }
    }

    pub fn open_link(self, href: &str) {
        let Ok(url) = Url::parse(href) else { return };
        match url.scheme() {
            "https" | "http" => Gds::current().ui().open_url(url),
            "mailto" => self.draft.mailto(&url, self.status),
            _ => {}
        }
    }

    pub fn original_visible(self) -> bool {
        self.mode.get() == Mode::Original && !self.draft.visible.get()
    }

    fn key(self) -> PageKey {
        PageKey {
            revision: self.revision.get(),
            index: self.selected.get(),
            remote: self.remote.get(),
        }
    }

    fn entries(self) -> Vec<AnyView> {
        self.messages.get().iter().enumerate().map(|(index, m)| {
            let title = subject(m);
            let sender = m.from.clone();
            AnyView::new(view! {
                Button(class = "mail-tab", style:min-height = "54px", class:mail-current = move || self.selected.get() == index,
                    variant = ButtonVariant::Ghost, size = ButtonSize::Sm, on:click = move |_| {
                        if self.selected.get_untracked() != index { self.select(index); }
                        self.draft.visible.set(false);
                    }) {
                        column(class = "mail-entry") {
                            text(class = "mail-entry-title") {{title}}
                            text(class = "mail-entry-from") {{sender}}
                        }
                    }
            })
        }).collect()
    }

    fn modes(self) -> Vec<AnyView> {
        [
            (Mode::Original, "mail-original"),
            (Mode::Simple, "mail-simple"),
            (Mode::Text, "mail-text"),
        ]
        .into_iter()
        .map(|(mode, key)| {
            AnyView::new(
                view! { Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                class:mail-current = move || self.mode.get() == mode,
                on:click = move |_| self.mode.set(mode)) {{text(key)}} },
            )
        })
        .collect()
    }

    fn page(self, key: PageKey) -> AnyView {
        let messages = self.messages.get_untracked();
        let Some(message) = messages.get(key.index) else {
            return AnyView::new(
                view! { text(class = "mail-empty", class:mail-hidden = move || self.draft.visible.get()) {{text("mail-empty")}} },
            );
        };
        let raw = Arc::clone(&message.raw);
        let links_source = Arc::clone(&raw);
        let title = subject(message);
        let sender = message.from.clone();
        let replying_to = sender.clone();
        let reply_subject = message.subject.clone();
        let opened = Memo::new(move |previous: Option<&bool>| {
            previous == Some(&true) || self.original_visible()
        });
        let native_messages = Rc::clone(&messages);
        let body = move || match self.mode.get() {
            Mode::Original => None,
            Mode::Simple => Some(reader::simplified(&native_messages[key.index], self)),
            Mode::Text => Some(reader::plain(&native_messages[key.index])),
        };
        let modes = self.modes();
        let copy = move || {
            let message = &messages[key.index];
            let value = if self.mode.get_untracked() == Mode::Text {
                message.text.clone()
            } else {
                message
                    .html
                    .as_ref()
                    .map(|h| h.plain())
                    .unwrap_or_else(|| message.text.clone())
            };
            reader::copy(value, self.status)
        };
        AnyView::new(view! {
            column(class = "mail-scroll", class:mail-hidden = move || self.draft.visible.get()) {
                column(class = "mail-page", class:mail-narrow = move || self.narrow.get(), class:mail-original-page = move || self.mode.get() == Mode::Original) {
                    text(class = "mail-subject") {{title}}
                    text(class = "mail-sender") {{sender}}
                    row(class = "mail-actions") {
                        {modes}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| self.draft.reply(&replying_to, &reply_subject)) {{text("mail-reply")}}
                    }
                    row(class = "mail-actions") {
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| self.narrow.update(|v| *v = !*v)) {{move || text(if self.narrow.get() { "mail-wide" } else { "mail-narrow" })}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| {
                            self.remote.update(|v| *v = !*v); self.mode.set(Mode::Original);
                        }) {{text(if key.remote { "mail-block-remote" } else { "mail-allow-remote" })}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| self.links.update(|v| *v = !*v)) {{text("mail-links")}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| copy()) {{text("mail-copy")}}
                    }
                    {move || self.links.get().then(|| self.link_list(&links_source))}
                    for _original in move || opened.get().then_some(()), key = |_: &()| () {
                        MailWebView(raw = Arc::clone(&raw), remote = key.remote, mail = self)
                    }
                    {body}
                }
            }
        })
    }

    fn link_list(self, raw: &[u8]) -> AnyView {
        let urls = presentation::links(raw).unwrap_or_default();
        if urls.is_empty() {
            return AnyView::new(view! { text(class = "mail-status") {{text("mail-no-links")}} });
        }
        let rows: Vec<_> = urls.into_iter().map(|url| {
            let label = url.clone();
            AnyView::new(view! { Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| {
                self.target.set(Some(url.clone()));
            }) {{label}} })
        }).collect();
        AnyView::new(view! { column(class = "mail-link-list") {{rows}} })
    }
}

fn subject(message: &Message) -> String {
    if message.subject.is_empty() {
        text("mail-no-subject")
    } else {
        message.subject.clone()
    }
}

pub fn workspace(messages: Rc<Vec<Message>>, start_inbox: bool, renderer: Renderer) -> AnyView {
    let mail = Mailbox::new(messages, renderer);
    if start_inbox {
        mail.receive();
    }
    AnyView::new(view! {
        Frame(without_sidebar = true) {
            NotificationHost {
                column(class = "mail-app") {
                    row(class = "mail-toolbar") {
                        text(class = "mail-brand") {{text("mail-title")}}
                        Button(size = ButtonSize::Sm, disabled = Signal::derive_local(move || mail.fetching.get()),
                            variant = ButtonVariant::Outline, on:click = move |_| mail.receive()) {{text("mail-receive")}}
                        Button(size = ButtonSize::Sm, on:click = move |_| mail.draft.visible.set(true)) {{text("mail-compose")}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| mail.toggle_theme()) {
                            {move || text(if mail.dark.get() { "mail-light" } else { "mail-dark" })}
                        }
                        text(class = "mail-status") {{move || mail.status.get()}}
                    }
                    {move || mail.target.get().map(|url| AnyView::new(reader::link_bar(mail, mail.target, url)))}
                    row(class = "mail-workspace") {
                        column(class = "mail-nav", a11y:label = text("mail-inbox")) {
                            text(class = "mail-folder") {{text(if start_inbox { "mail-folder" } else { "mail-inbox" })}}
                            {move || mail.entries()}
                        }
                        column(class = "mail-content") {
                            for page in move || [mail.key()], key = |key: &PageKey| *key {
                                {mail.page(page)}
                            }
                            {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                        }
                    }
                }
            }
        }
    })
}
