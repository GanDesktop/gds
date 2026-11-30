use anyhow::{Result, anyhow};
use gds::{app::Gds, i18n::text_untracked as text};
use std::rc::Rc;
use url::Url;
use zgui::view::Scoped;
use zgui::{
    prelude::*,
    reactive::{Owner, StoredValue, Trigger},
};

mod accounts;
mod agenda;
mod archive;
mod chrome;
mod compose;
mod contacts;
mod conversations;
pub(crate) mod desktop;
mod diagnostics;
mod document;
mod download;
mod extensions;
mod folders;
mod guide;
mod keyboard;
mod list_navigation;
mod manage;
mod message_list;
mod migration;
mod openpgp;
mod organize;
mod privacy;
mod profiles;
mod reader;
mod reminders;
mod search;
mod smime;
mod storage;
mod subpages;
mod sync;
use subpages::{Location, ReturnFocus, Subpage};
mod webview;
mod workspace;
use crate::{
    entities::message::Message,
    features::{render::Renderer, transport},
};
use compose::Draft;

use crate::features::workspace::{
    Mode,
    display::{Display, Preferences},
};

/// UI resources shared by native windows of this application, including detached EML readers.
#[derive(Clone, Copy)]
pub(crate) struct UiState {
    display: Preferences,
    privacy_changes: Trigger,
}
impl UiState {
    pub(crate) fn new(gds: &Gds, display: Display) -> Self {
        gds.with(|| Self {
            display: Preferences::new(display),
            privacy_changes: Trigger::new(),
        })
    }

    pub(crate) fn apply_display(self, gds: &Gds) -> Result<()> {
        self.display.apply_initial(gds)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct WindowServices {
    ui: UiState,
    sync: sync::Shared,
}

impl WindowServices {
    pub(crate) fn new(ui: UiState, hub: std::sync::Arc<transport::monitor::Hub>) -> Self {
        Self {
            ui,
            sync: StoredValue::new_local(hub),
        }
    }
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
struct PageKey {
    revision: u64,
    selected_key: Selection,
    policy_generation: u64,
    remote: bool,
}

// The active view survives a refresh that shifts its row in the inbox.
#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Selection {
    Local(usize),
    Imap(u32, u32),
}

#[derive(Clone)]
struct ImageChoice {
    digest: [u8; 32],
    selection: Selection,
    folder: String,
    allowed: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Mailbox {
    ui: UiState,
    window_owner: StoredValue<Owner, LocalStorage>,
    profiles: profiles::Profiles,
    location: RwSignal<Location, LocalStorage>,
    return_focus: StoredValue<ReturnFocus, LocalStorage>,
    pub account: StoredValue<transport::Account, LocalStorage>,
    pub renderer: StoredValue<Renderer, LocalStorage>,
    messages: RwSignal<Rc<Vec<Message>>, LocalStorage>,
    revision: RwSignal<u64>,
    selected: RwSignal<usize>,
    workspace: workspace::Panel,
    seen: workspace::Seen,
    mode: RwSignal<Mode>,
    zoom: RwSignal<u16>,
    find_shortcut: RwSignal<u64>,
    remote: RwSignal<Option<ImageChoice>>,
    privacy: privacy::Privacy,
    diagnostics: diagnostics::Diagnostics,
    guide: guide::Guide,
    reminders: reminders::Panel,
    showing_reader: RwSignal<bool>,
    single_pane: Signal<bool, LocalStorage>,
    filter: RwSignal<String, LocalStorage>,
    links: RwSignal<bool>,
    target: reader::LinkTarget,
    active_folder: RwSignal<String, LocalStorage>,
    archive: archive::LocalFolders,
    contacts: contacts::Contacts,
    migration: migration::Migration,
    local_original: bool,
    folder_tools: manage::FolderTools,
    downloads: download::Downloads,
    sync: sync::Panel,
    storage: storage::Storage,
    conversations: conversations::Conversations,
    organize: organize::Organize,
    folders: RwSignal<Vec<crate::entities::inbox::Folder>, LocalStorage>,
    sync_revision: RwSignal<u64>,
    request: RwSignal<u64>,
    selection_intent: RwSignal<u64>,
    offline: RwSignal<bool>,
    fetching: RwSignal<bool>,
    keys: keyboard::Keyboard,
    listing: list_navigation::Navigation,
    epoch: RwSignal<Option<u32>>,
    pub status: RwSignal<String>,
    sync_summary: RwSignal<Option<SyncSummary>, LocalStorage>,
    render_notice: RwSignal<Option<String>>,
    draft: Draft,
    files: document::FileActions,
    search: search::Search,
}

#[derive(Clone)]
struct SyncSummary {
    cached: bool,
    count: u32,
    skipped: usize,
    unavailable: Vec<String>,
}
impl SyncSummary {
    fn label(&self) -> String {
        let count = i64::from(self.count);
        let mut label = if self.cached {
            gds::t!("mail-sync-cached", count)
        } else {
            gds::t!("mail-sync-complete", count)
        };
        if self.skipped > 0 {
            label.push_str(&format!(" · {} {}", text("mail-skipped"), self.skipped));
        }
        if !self.unavailable.is_empty() {
            label.push_str(&format!(
                " · {}",
                gds::t!(
                    "mail-download-unavailable",
                    folders = self.unavailable.join(", ")
                )
            ));
        }
        label
    }
}
impl Mailbox {
    fn new(
        messages: Rc<Vec<Message>>,
        renderer: Renderer,
        single_pane: Signal<bool, LocalStorage>,
        workspace: workspace::Panel,
        offline: bool,
        profiles: profiles::Profiles,
        services: WindowServices,
    ) -> Self {
        let account = profiles.current();
        let offline = RwSignal::new(offline);
        let status = RwSignal::new(String::new());
        Self {
            ui: services.ui,
            profiles,
            location: RwSignal::new_local(Location::Mailbox),
            return_focus: StoredValue::new_local(ReturnFocus::default()),
            account: StoredValue::new_local(account.clone()),
            window_owner: StoredValue::new_local(
                Owner::current().expect("mail workspace has a window owner"),
            ),
            renderer: StoredValue::new_local(renderer),
            messages: RwSignal::new_local(messages),
            revision: RwSignal::new(0),
            selected: RwSignal::new(0),
            workspace,
            seen: workspace::Seen::new(),
            mode: RwSignal::new(workspace.layout.get_untracked().mode),
            zoom: RwSignal::new(workspace.layout.get_untracked().zoom),
            find_shortcut: RwSignal::new(0),
            remote: RwSignal::new(None),
            privacy: privacy::Privacy::new(&account, services.ui.privacy_changes),
            diagnostics: diagnostics::Diagnostics::new(),
            guide: guide::Guide::new(),
            reminders: reminders::Panel::new(),
            showing_reader: RwSignal::new(false),
            single_pane,
            filter: RwSignal::new_local(String::new()),
            links: RwSignal::new(false),
            target: RwSignal::new(None),
            active_folder: RwSignal::new_local("INBOX".into()),
            archive: archive::LocalFolders::new(),
            contacts: contacts::Contacts::new(),
            migration: migration::Migration::new(),
            local_original: false,
            folder_tools: manage::FolderTools::new(),
            downloads: download::Downloads::new(),
            sync: sync::Panel::new(services.sync),
            storage: storage::Storage::new(),
            conversations: conversations::Conversations::new(),
            organize: organize::Organize::new(),
            folders: RwSignal::new_local(Vec::new()),
            sync_revision: RwSignal::new(0),
            request: RwSignal::new(0),
            selection_intent: RwSignal::new(0),
            offline,
            fetching: RwSignal::new(false),
            keys: keyboard::Keyboard::new(),
            listing: list_navigation::Navigation::new(),
            epoch: RwSignal::new(None),
            status,
            sync_summary: RwSignal::new_local(None),
            render_notice: RwSignal::new(None),
            draft: Draft::new(status, account, offline),
            files: document::FileActions::new(status),
            search: search::Search::new(),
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
        self.window_owner.with_value(|owner| {
            owner.with(|| {
                drop(zgui::task::spawn_local(async move {
                    done(
                        task.await
                            .map_err(|e| anyhow!(e.to_string()))
                            .and_then(|r| r),
                    );
                }));
            })
        });
    }

    fn select(self, index: usize) {
        self.files.selection_changed();
        self.render_notice.set(None);
        self.remote.set(None);
        self.links.set(false);
        self.target.set(None);
        self.selected.set(index);
        self.sync_summary.set(None);
        self.status.set(String::new());
    }

    fn apply_page(
        self,
        page: transport::Page,
        range: crate::entities::inbox::listing::Range,
        cached: bool,
    ) {
        let old = self.messages.get_untracked();
        let previous = self.selected.get_untracked();
        let list_focused = zgui::view::focused_node()
            .get_untracked()
            .is_some_and(|id| self.listing.viewport.contains(id));
        let current = old.get(previous);
        let keep = current
            .and_then(|m| m.remote_id)
            .and_then(|id| page.messages.iter().position(|m| m.remote_id == Some(id)));
        let same_body = keep
            .zip(current)
            .is_some_and(|(i, m)| page.messages[i].raw == m.raw);
        // zgui flushes these signal writes together on its next frame.
        let selected = keep.unwrap_or_else(|| previous.min(page.messages.len().saturating_sub(1)));
        if same_body {
            self.selected.set(selected);
        } else {
            self.select(selected);
            self.revision.update(|generation| *generation += 1);
        }
        if self.epoch.get_untracked() != Some(page.uid_validity) {
            self.organize.reset();
        }
        self.messages.set(Rc::new(page.messages));
        self.organize.constrain(self.organize.visible(self));
        self.listing.range.set(range);
        self.epoch.set(Some(page.uid_validity));
        if self.reconcile_filter() && list_focused {
            self.listing.focus_row(self.selected.get_untracked());
        }
        self.sync_summary.set(Some(SyncSummary {
            cached,
            count: page.mailbox_count,
            skipped: page.skipped,
            unavailable: page.unavailable_pins,
        }));
        self.status.set(String::new());
    }

    fn toggle_theme(self) {
        use crate::features::workspace::display::{Palette, Update};
        let next = match Gds::current().appearance().theme().mode_untracked() {
            gds::appearance::theme::Mode::Light => Palette::Dark,
            gds::appearance::theme::Mode::Dark => Palette::Light,
        };
        if let Err(error) = self.ui.display.update(Update::Palette(next)) {
            self.status.set(error.to_string());
        }
    }

    fn link_notice(self, url: &Url) -> Option<crate::features::links::Notice> {
        self.messages.with_untracked(|messages| {
            let document = messages
                .get(self.selected.get_untracked())
                .and_then(|m| m.html.as_ref());
            crate::features::links::inspect(url, document)
        })
    }

    pub fn open_link(self, href: &str) {
        let Ok(url) = Url::parse(href) else { return };
        if self.link_notice(&url).is_some() {
            self.target.set(Some(url.into()));
        } else {
            self.follow_link(url);
        }
    }

    fn follow_link(self, url: Url) {
        match url.scheme() {
            "https" | "http" => Gds::current().ui().open_url(url),
            "mailto" => self.draft.mailto(&url, self.status),
            _ => {}
        }
    }

    pub fn original_visible(self) -> bool {
        self.mode.get() == Mode::Original
            && !self.archive.open.get()
            && self.subpage().is_none()
            && !self.conversations.is_open()
            && !self.search.is_open()
            && !self.draft.visible.get()
            && (!self.single_pane.get() || self.showing_reader.get())
            && self.has_matches()
    }

    fn render_failed(self, reason: String) {
        eprintln!("Failed to render original message: {reason}");
        if self.mode.get_untracked() == Mode::Original {
            self.mode.set(Mode::Simple);
            self.render_notice.set(Some(text("mail-render-fallback")));
        }
        // The next click on Original mounts a new session. Hidden and superseded pages
        // must never switch the active message or lose an open draft.
        self.revision.update(|n| *n += 1);
    }

    fn choose_images(self, key: PageKey) {
        if self.key() != key {
            return;
        }
        self.messages.with_untracked(|v| {
            if let Some(message) = v.get(self.selected.get_untracked()) {
                self.remote.set(Some(ImageChoice {
                    digest: message.digest,
                    selection: key.selected_key,
                    folder: self.active_folder.get_untracked(),
                    allowed: !key.remote,
                }));
            }
        });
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
            policy_generation: self.privacy.generation(),
            remote: self.messages.with(|messages| {
                messages.get(i).is_some_and(|m| {
                    self.remote
                        .with(|choice| {
                            choice
                                .as_ref()
                                .filter(|item| {
                                    item.digest == m.digest
                                        && item.selection == selected_key
                                        && self
                                            .active_folder
                                            .with(|current| current == &item.folder)
                                })
                                .map(|item| item.allowed)
                        })
                        .unwrap_or_else(|| self.privacy.allows(m))
                })
            }),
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

fn workspace(
    messages: Rc<Vec<Message>>,
    start_inbox: bool,
    offline: bool,
    renderer: Renderer,
    account: transport::Account,
    services: WindowServices,
    desktop: Option<desktop::Host>,
) -> AnyView {
    services.ui.display.setup_timestamps();
    let desktop = StoredValue::new_local(desktop);
    let local_files = !start_inbox && !messages.is_empty();
    let screen = try_use_window().map(|window| window.size());
    let width = Signal::derive_local(move || {
        screen.map_or(gds::ui::window::INITIAL_WIDTH, |size| size.get().width.0)
    });
    let workspace = workspace::Panel::new(width, services.ui.display);
    let split = workspace.split;
    let can_split = workspace.can_split;
    let single_pane = Signal::derive_local(move || !split.get());
    let profiles = profiles::Profiles::new(account);
    let initial_messages = StoredValue::new_local(messages);
    let renderer = StoredValue::new_local(renderer);
    AnyView::new(view! {
        for version in move || [profiles.generation.get()], key = |version: &u64| *version {
            {Scoped::new(move || {
                let local = version == 0 && local_files;
                let initial = if local { initial_messages.get_value() } else { Rc::default() };
                let mail = Mailbox::new(initial.clone(), renderer.get_value(), single_pane, workspace, offline, profiles, services);
                mail.restore_order("INBOX");
                mail.seen.observe(mail);
                mail.showing_reader.set(local && initial.len() == 1);
                if offline { mail.draft.queue.restore_offline(mail); } else { mail.draft.queue.reconnect(mail); }
                if !local {mail.sync.start(mail,desktop.with_value(Option::is_none));mail.draft.queue.start_clock(mail);mail.reminders.start(mail);mail.contacts.start_directories(mail);}
                if !local && profiles.current().has_incoming() {
                    mail.organize.initialize(mail);
                    mail.search.library.reload(mail);
                    mail.load_folders(!offline);
                    if let Some((folder,epoch,uid)) = profiles.take_target() {
                        mail.open_cached_hit(folder,epoch,uid);
                    } else {
                        mail.reload_list(false);
                    }
                }
                if profiles.has_notice() { mail.workspace.show_accounts(mail, false); }
                desktop.with_value(|host| {if let Some(host)=host {host.attach(mail);}});
                AnyView::new(view! {
                    for language in move || [Gds::current().i18n().language()], key = |language: &gds::i18n::Language| *language {
                        {Scoped::new(move || {
                            if !local && let Some(window)=try_use_window() { window.set_title(text("mail-title")); }
                            let _ = language;
                            chrome::window(mail,local,width,split,can_split)
                        })}
                    }
                })
            })}
        }
    })
}
