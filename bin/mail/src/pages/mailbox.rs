use gds::{app::Gds, i18n::text_untracked as text};
use std::rc::Rc;
use url::Url;
use zgui::{
    prelude::*,
    reactive::{StoredValue, Trigger},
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
mod styles;
mod subpages;
mod sync;
use subpages::{Location, Subpage};
mod tasks;
mod window;
use reader::PageKey;
mod workspace;
use crate::{entities::message::Message, features::transport};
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

#[derive(Clone, Copy)]
pub(super) struct Mailbox {
    reader: reader::Reading,
    folder: folders::FolderState,
    tasks: tasks::WindowTasks,
    ui: UiState,
    profiles: profiles::Profiles,
    location: Location,
    pub account: StoredValue<transport::Account, LocalStorage>,
    workspace: workspace::Panel,
    seen: workspace::Seen,
    privacy: privacy::Privacy,
    diagnostics: diagnostics::Diagnostics,
    guide: guide::Guide,
    reminders: reminders::Panel,
    single_pane: Signal<bool, LocalStorage>,
    archive: archive::LocalFolders,
    contacts: contacts::Contacts,
    migration: migration::Migration,
    folder_tools: manage::FolderTools,
    downloads: download::Downloads,
    sync: sync::Panel,
    storage: storage::Storage,
    conversations: conversations::Conversations,
    organize: organize::Organize,
    offline: RwSignal<bool>,
    keys: keyboard::Keyboard,
    listing: list_navigation::Navigation,
    pub status: RwSignal<String>,
    draft: Draft,
    files: document::FileActions,
    search: search::Search,
}

impl Mailbox {
    fn new(
        messages: Rc<Vec<Message>>,
        single_pane: Signal<bool, LocalStorage>,
        workspace: workspace::Panel,
        offline: bool,
        profiles: profiles::Profiles,
        services: WindowServices,
    ) -> Self {
        let account = profiles.current();
        let offline = RwSignal::new(offline);
        let status = RwSignal::new(String::new());
        let tasks = tasks::WindowTasks::new("Mail workspace");
        let saved_account = StoredValue::new_local(account.clone());
        Self {
            reader: reader::Reading::new(messages, &workspace.layout.get_untracked()),
            folder: folders::FolderState::new(),
            tasks,
            ui: services.ui,
            profiles,
            location: Location::new(),
            account: saved_account,
            workspace,
            seen: workspace::Seen::new(),
            privacy: privacy::Privacy::new(&account, services.ui.privacy_changes),
            diagnostics: diagnostics::Diagnostics::new(tasks, saved_account, offline),
            guide: guide::Guide::new(),
            reminders: reminders::Panel::new(),
            single_pane,
            archive: archive::LocalFolders::new(),
            contacts: contacts::Contacts::new(),
            migration: migration::Migration::new(),
            folder_tools: manage::FolderTools::new(),
            downloads: download::Downloads::new(),
            sync: sync::Panel::new(services.sync),
            storage: storage::Storage::new(),
            conversations: conversations::Conversations::new(),
            organize: organize::Organize::new(),
            offline,
            keys: keyboard::Keyboard::new(),
            listing: list_navigation::Navigation::new(),
            status,
            draft: Draft::new(status, account, offline, tasks),
            files: document::FileActions::new(status),
            search: search::Search::new(),
        }
    }

    fn archived_reader(self, messages: Rc<Vec<Message>>) -> Self {
        // The archive reads local originals. Its selection, keyboard focus and I/O end
        // with this document, while replies and attachment actions belong to the window.
        let reader = self
            .reader
            .archive(messages, &self.workspace.layout.get_untracked());
        let keys = self.keys.for_document();
        Self {
            reader,
            keys,
            tasks: tasks::WindowTasks::new("Mail archive reader"),
            offline: RwSignal::new(true),
            folder: folders::FolderState::new(),
            listing: list_navigation::Navigation::new(),
            organize: organize::Organize::new(),
            seen: workspace::Seen::new(),
            ..self
        }
    }

    fn select(self, index: usize) {
        self.files.selection_changed();
        self.reader.select(index);
        self.folder.sync_summary.set(None);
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

    pub fn open_link(self, href: &str) {
        let Ok(url) = Url::parse(href) else { return };
        if self.reader.link_notice(&url).is_some() {
            self.reader.target.set(Some(url.into()));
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

    fn key(self) -> PageKey {
        self.reader.key(self.privacy.generation())
    }

    pub fn original_visible(self) -> bool {
        self.reader.mode.get() == Mode::Original
            && self.reader.in_workspace(self.archive.open.get())
            && self.subpage().is_none()
            && !self.conversations.is_open()
            && !self.search.is_open()
            && !self.draft.visible.get()
            && (!self.single_pane.get() || self.reader.showing_reader.get())
            && self.has_matches()
    }
}

fn subject(message: &Message) -> String {
    if message.subject.is_empty() {
        text("mail-no-subject")
    } else {
        message.subject.clone()
    }
}
