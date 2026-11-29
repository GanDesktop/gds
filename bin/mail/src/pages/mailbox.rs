use anyhow::{Result, anyhow};
use gds::{app::Gds, i18n::text_untracked as text};
use std::rc::Rc;
use url::Url;
use zgui::{prelude::*, reactive::StoredValue};

mod chrome;
mod compose;
mod document;
mod message_list;
mod reader;
mod webview;
use crate::{
    entities::message::Message,
    features::{render::Renderer, transport},
};
use compose::Draft;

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
    showing_reader: RwSignal<bool>,
    single_pane: Signal<bool, LocalStorage>,
    filter: RwSignal<String, LocalStorage>,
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
    fn new(
        messages: Rc<Vec<Message>>,
        renderer: Renderer,
        single_pane: Signal<bool, LocalStorage>,
    ) -> Self {
        let status = RwSignal::new(String::new());
        Self {
            renderer: StoredValue::new_local(renderer),
            messages: RwSignal::new_local(messages),
            revision: RwSignal::new(0),
            selected: RwSignal::new(0),
            mode: RwSignal::new(Mode::Original),
            narrow: RwSignal::new(false),
            remote: RwSignal::new(false),
            showing_reader: RwSignal::new(false),
            single_pane,
            filter: RwSignal::new_local(String::new()),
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
        self.reconcile_filter();
        let count = i64::from(page.mailbox_count);
        let mut label = if cached {
            gds::t_untracked!("mail-sync-cached", count)
        } else {
            gds::t_untracked!("mail-sync-complete", count)
        };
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
        use gds::appearance::theme::{Mode, ModePreference};
        let gds = Gds::current();
        let theme = gds.appearance().theme();
        let mut appearance = theme.prepared().with_untracked(|p| p.appearance().clone());
        appearance.mode = match theme.mode_untracked() {
            Mode::Light => ModePreference::Dark,
            Mode::Dark => ModePreference::Light,
        };
        if let Err(error) = theme.apply(&appearance) {
            self.status.set(error.to_string());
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
        self.mode.get() == Mode::Original
            && !self.draft.visible.get()
            && (!self.single_pane.get() || self.showing_reader.get())
            && self.has_matches()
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
    let screen = try_use_window().map(|window| window.size());
    let width = Signal::derive_local(move || {
        screen.map_or(gds::ui::window::INITIAL_WIDTH, |size| size.get().width.0)
    });
    let single_pane = Signal::derive_local(move || width.get() > 0. && width.get() < 760.);
    let mail = Mailbox::new(messages, renderer, single_pane);
    if start_inbox {
        mail.load_cached(vec![None], !offline);
    }
    chrome::window(mail, local_files, width)
}
