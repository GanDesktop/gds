//! Browse private local folders independently of the live account and its IMAP pagination.
mod commands;
mod header;
mod view;
use super::{Mailbox, text};
use crate::{
    entities::{
        archive::{Folder, Letter},
        message::Message,
    },
    features::archive,
};
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use zgui::prelude::*;
use zgui::reactive::on_cleanup_local;

#[derive(Clone)]
enum Source {
    File(Arc<[u8]>),
    Server {
        folder: String,
        epoch: u32,
        uid: u32,
    },
}
#[derive(Clone)]
struct OpenLetter {
    id: String,
    items: Rc<Vec<Message>>,
}
#[derive(Clone, Copy)]
pub(super) struct LocalFolders {
    pub(super) open: RwSignal<bool>,
    folders: RwSignal<Vec<Folder>, LocalStorage>,
    selected: RwSignal<String>,
    letters: RwSignal<Vec<Letter>, LocalStorage>,
    offset: RwSignal<usize>,
    more: RwSignal<bool>,
    document: RwSignal<Option<OpenLetter>, LocalStorage>,
    restore_focus: StoredValue<Option<String>, LocalStorage>,
    request: RwSignal<u64>,
    source: RwSignal<Option<Source>, LocalStorage>,
    name: RwSignal<String, LocalStorage>,
    notice: RwSignal<String>,
    busy: RwSignal<bool>,
    loading: RwSignal<bool>,
    cancellable: RwSignal<bool>,
    running: StoredValue<Arc<AtomicBool>, LocalStorage>,
}
impl LocalFolders {
    pub(super) fn new() -> Self {
        let token = Arc::new(AtomicBool::new(true));
        let cancel = Arc::clone(&token);
        on_cleanup_local(move || cancel.store(false, Ordering::Release));
        Self {
            open: RwSignal::new(false),
            folders: RwSignal::new_local(Vec::new()),
            selected: RwSignal::new(String::new()),
            letters: RwSignal::new_local(Vec::new()),
            offset: RwSignal::new(0),
            more: RwSignal::new(false),
            document: RwSignal::new_local(None),
            restore_focus: StoredValue::new_local(None),
            request: RwSignal::new(0),
            source: RwSignal::new_local(None),
            name: RwSignal::new_local(String::new()),
            notice: RwSignal::new(String::new()),
            busy: RwSignal::new(false),
            loading: RwSignal::new(false),
            cancellable: RwSignal::new(false),
            running: StoredValue::new_local(token),
        }
    }
    pub(super) fn close(self) {
        self.open.set(false);
        self.restore_focus.set_value(None);
        self.loading.set(false);
        self.source.set(None);
        self.document.set(None);
        self.request.update(|v| *v += 1);
    }
    pub(super) fn active(self, mail: Mailbox) -> bool {
        self.open.get()
            && !mail.search.is_open()
            && !mail.draft.visible.get()
            && !mail.conversations.is_open()
    }
    pub(super) fn show_folder(self, mail: Mailbox, id: String) {
        self.selected.set(id);
        self.show(mail);
    }
    pub(super) fn show(self, mail: Mailbox) {
        mail.conversations.close();
        mail.close_subpage();
        mail.search.leave();
        mail.draft.visible.set(false);
        mail.reader.target.set(None);
        self.open.set(true);
        self.restore_focus.set_value(None);
        self.document.set(None);
        self.source.set(None);
        self.reload(mail, self.selected.get_untracked(), 0);
    }
    pub(super) fn refresh_current(self, mail: Mailbox) {
        if self.open.get_untracked() {
            self.reload(
                mail,
                self.selected.get_untracked(),
                self.offset.get_untracked(),
            );
        }
    }
    pub(super) fn capture(self, mail: Mailbox) {
        let source = mail.reader.messages.with_untracked(|all| {
            all.get(mail.reader.selected.get_untracked())
                .map(|m| match m.remote_id {
                    Some((epoch, uid)) => Source::Server {
                        folder: mail.folder.active.get_untracked(),
                        epoch,
                        uid,
                    },
                    None => Source::File(m.raw.clone()),
                })
        });
        self.show(mail);
        self.source.set(source);
    }
    fn next(self) -> u64 {
        self.request.update(|v| *v += 1);
        self.request.get_untracked()
    }
    fn reload(self, mail: Mailbox, preferred: String, offset: usize) {
        let version = self.next();
        self.loading.set(true);
        self.selected.set(preferred.clone());
        mail.tasks.run_blocking(
            "List local mail folders",
            move || {
                let db = archive::open()?;
                let folders = db.folders()?;
                let selected = folders
                    .iter()
                    .find(|f| f.id == preferred)
                    .or_else(|| folders.first())
                    .map(|f| f.id.clone())
                    .unwrap_or_default();
                let mut letters = if selected.is_empty() {
                    vec![]
                } else {
                    db.letters(&selected, offset, 51)?
                };
                let more = letters.len() > 50;
                letters.truncate(50);
                Ok((folders, selected, letters, more))
            },
            move |result| {
                if self.request.get_untracked() != version {
                    return;
                }
                self.loading.set(false);
                match result {
                    Ok((folders, selected, letters, more)) => {
                        self.folders.set(folders);
                        self.selected.set(selected);
                        self.letters.set(letters);
                        self.offset.set(offset);
                        self.more.set(more);
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
    pub(super) fn footer(self) -> String {
        self.folders.with(|folders| {
            folders
                .iter()
                .find(|f| f.id == self.selected.get())
                .map(|f| {
                    gds::t!(
                        "mail-local-stats",
                        count = f.messages,
                        bytes = super::document::format_bytes(f.bytes.max(0) as u64)
                    )
                })
                .unwrap_or_else(|| text("mail-local-title"))
        })
    }
    fn read(self, mail: Mailbox, id: String) {
        let version = self.next();
        let origin = id.clone();
        mail.tasks.run_blocking(
            "Open local mail",
            move || archive::read(&id),
            move |result| {
                if version != self.request.get_untracked() {
                    return;
                }
                match result {
                    Ok(message) => {
                        self.document.set(Some(OpenLetter {
                            id: origin,
                            items: Rc::new(vec![message]),
                        }));
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
    fn back_to_letter(self) {
        self.restore_focus.set_value(
            self.document
                .with_untracked(|doc| doc.as_ref().map(|letter| letter.id.clone())),
        );
        self.document.set(None);
    }
    fn job(
        self,
        mail: Mailbox,
        cancellable: bool,
        work: impl FnOnce(Arc<AtomicBool>) -> anyhow::Result<(String, Option<String>)> + Send + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        let navigation = self.request.get_untracked();
        self.cancellable.set(cancellable);
        self.busy.set(true);
        self.notice.set(String::new());
        let running = self.running.get_value();
        running.store(true, Ordering::Release);
        mail.tasks.run_blocking(
            "Transfer local mail",
            move || work(running),
            move |result| {
                self.busy.set(false);
                match result {
                    Ok((summary, folder)) => {
                        self.notice.set(summary);
                        if self.open.get_untracked() {
                            if navigation == self.request.get_untracked() {
                                self.reload(
                                    mail,
                                    folder.unwrap_or_else(|| self.selected.get_untracked()),
                                    0,
                                );
                            } else if self.document.with_untracked(Option::is_none) {
                                self.reload(
                                    mail,
                                    self.selected.get_untracked(),
                                    self.offset.get_untracked(),
                                );
                            }
                        }
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
}
