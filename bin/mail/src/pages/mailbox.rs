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

mod compose;
mod reader;
mod webview;
use crate::{
    entities::message::Message,
    features::{
        render::{self, Renderer},
        transport,
    },
    shared::theme::theme,
};
use compose::Draft;
use webview::MailWebViewProps;

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Mode {
    Original,
    Simple,
    Text,
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
struct PageKey {
    revision: u64,
    selected_key: Selection,
    remote: bool,
}

// The active view survives a refresh that shifts its row in the inbox.
#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Selection {
    Local(usize),
    Imap(u32, u32),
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
    history: RwSignal<Vec<Option<u32>>>,
    next_before: RwSignal<Option<u32>>,
    epoch: RwSignal<Option<u32>>,
    pub status: RwSignal<String>,
    render_notice: RwSignal<Option<String>>,
    draft: Draft,
}

impl Mailbox {
    fn new(messages: Rc<Vec<Message>>, renderer: Renderer) -> Self {
        let status = RwSignal::new(String::new());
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
            history: RwSignal::new(vec![None]),
            next_before: RwSignal::new(None),
            epoch: RwSignal::new(None),
            status,
            render_notice: RwSignal::new(None),
            draft: Draft::new(status),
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
        self.render_notice.set(None);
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
            "Synchronize IMAP inbox",
            transport::refresh,
            move |result| {
                self.fetching.set(false);
                match result {
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-refresh-failed"))),
                    Ok(page) => self.apply_page(page, vec![None], false),
                }
            },
        );
    }

    fn load_cached(self, history: Vec<Option<u32>>, sync_after: bool) {
        if self.fetching.get_untracked() {
            return;
        }
        let before = history.last().copied().flatten();
        self.fetching.set(true);
        self.run_blocking(
            "Read saved inbox",
            move || transport::load_cached(before),
            move |result| {
                self.fetching.set(false);
                match result {
                    Ok(Some(page))
                        if before.is_some()
                            && self.epoch.get_untracked() != Some(page.uid_validity) =>
                    {
                        // Another client refreshed this folder into a new UID namespace.
                        self.load_cached(vec![None], sync_after);
                        return;
                    }
                    Ok(Some(page)) => self.apply_page(page, history, true),
                    Ok(None) => self.status.set(text("mail-no-cache")),
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-cache-error"))),
                }
                if sync_after {
                    self.receive();
                }
            },
        );
    }

    fn apply_page(self, page: transport::Page, history: Vec<Option<u32>>, cached: bool) {
        let old = self.messages.get_untracked();
        let current = old.get(self.selected.get_untracked());
        let keep = current
            .and_then(|m| m.remote_id)
            .and_then(|id| page.messages.iter().position(|m| m.remote_id == Some(id)));
        let same_body = keep
            .zip(current)
            .is_some_and(|(i, m)| page.messages[i].raw == m.raw);
        // zgui flushes these signal writes together on its next frame.
        if same_body {
            self.selected.set(keep.unwrap_or(0));
        } else {
            self.select(keep.unwrap_or(0));
            self.revision.update(|generation| *generation += 1);
        }
        self.messages.set(Rc::new(page.messages));
        self.history.set(history);
        self.next_before.set(page.next_before);
        self.epoch.set(Some(page.uid_validity));
        let mut label = format!(
            "{} · {} {}",
            text(if cached {
                "mail-cached"
            } else {
                "mail-received"
            }),
            text("mail-server-count"),
            page.mailbox_count
        );
        if page.skipped > 0 {
            label.push_str(&format!(" · {} {}", text("mail-skipped"), page.skipped));
        }
        self.status.set(label);
    }

    fn older(self) {
        if let Some(uid) = self.next_before.get_untracked() {
            let mut history = self.history.get_untracked();
            history.push(Some(uid));
            self.load_cached(history, false);
        }
    }

    fn newer(self) {
        let mut history = self.history.get_untracked();
        if history.len() > 1 {
            history.pop();
            self.load_cached(history, false);
        }
    }

    fn toggle_theme(self) {
        let next = !self.dark.get_untracked();
        match Gds::current().appearance().theme().apply(&theme(next)) {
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

    fn render_failed(self, reason: String) {
        if self.mode.get_untracked() == Mode::Original {
            self.mode.set(Mode::Simple);
            self.render_notice
                .set(Some(format!("{} · {reason}", text("mail-render-fallback"))));
        }
        // The next click on Original mounts a new session. Hidden and superseded pages
        // must never switch the active message or lose an open draft.
        self.revision.update(|n| *n += 1);
    }

    fn key(self) -> PageKey {
        let i = self.selected.get();
        let selected_key = self
            .messages
            .with(|messages| messages.get(i).and_then(|m| m.remote_id))
            .map(|(epoch, uid)| Selection::Imap(epoch, uid))
            .unwrap_or(Selection::Local(i));
        PageKey {
            revision: self.revision.get(),
            selected_key,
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
                on:click = move |_| { self.render_notice.set(None); self.mode.set(mode); }) {{text(key)}} },
            )
        })
        .collect()
    }

    fn page(self, key: PageKey, active_page: Memo<PageKey>) -> AnyView {
        let messages = self.messages.get_untracked();
        let index = self.selected.get_untracked();
        let Some(message) = messages.get(index) else {
            return AnyView::new(
                view! { text(class = "mail-empty", class:mail-hidden = move || self.draft.visible.get()) {{text("mail-empty")}} },
            );
        };
        let raw = Arc::clone(&message.raw);
        let links_source = Arc::clone(&raw);
        let title = subject(message);
        let sender = message.from.clone();
        let replying_to = message.reply_to.clone();
        let reply_subject = message.subject.clone();
        let opened = Memo::new(move |previous: Option<&bool>| {
            previous == Some(&true) || self.original_visible()
        });
        let native_messages = Rc::clone(&messages);
        let body = move || match self.mode.get() {
            Mode::Original => None,
            Mode::Simple => Some(reader::simplified(&native_messages[index], move |link| {
                self.open_link(link)
            })),
            Mode::Text => Some(reader::plain(&native_messages[index])),
        };
        let modes = self.modes();
        let copy = move || {
            let message = &messages[index];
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
                    {move || (self.mode.get() == Mode::Simple).then(|| self.render_notice.get()).flatten().map(|notice| view! {
                        text(class = "mail-status") {{notice}}
                    })}
                    {move || self.links.get().then(|| self.link_list(&links_source))}
                    for _original in move || opened.get().then_some(()), key = |_: &()| () {
                        MailWebView(raw = Arc::clone(&raw), page = key, active_page = active_page, mail = self)
                    }
                    {body}
                }
            }
        })
    }

    fn link_list(self, raw: &[u8]) -> AnyView {
        let urls = render::links(raw).unwrap_or_default();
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

pub fn workspace(
    messages: Rc<Vec<Message>>,
    start_inbox: bool,
    offline: bool,
    renderer: Renderer,
) -> AnyView {
    let local_files = !start_inbox && !messages.is_empty();
    let mail = Mailbox::new(messages, renderer);
    let active_page = Memo::new(move |_| mail.key());
    if start_inbox {
        mail.load_cached(vec![None], !offline);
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
                            text(class = "mail-folder") {{text(if local_files { "mail-inbox" } else { "mail-folder" })}}
                            {move || mail.entries()}
                            {move || (mail.history.with(|h| h.len() > 1) || mail.next_before.get().is_some()).then(|| view! {
                                row(class = "mail-actions") {
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                                        disabled = Signal::derive_local(move || mail.fetching.get() || mail.history.with(|h| h.len() <= 1)),
                                        on:click = move |_| mail.newer()) {{text("mail-newer")}}
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                                        disabled = Signal::derive_local(move || mail.fetching.get() || mail.next_before.get().is_none()),
                                        on:click = move |_| mail.older()) {{text("mail-older")}}
                                }
                            })}
                        }
                        column(class = "mail-content") {
                            for page in move || [active_page.get()], key = |key: &PageKey| *key {
                                {mail.page(page, active_page)}
                            }
                            {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                        }
                    }
                }
            }
        }
    })
}
