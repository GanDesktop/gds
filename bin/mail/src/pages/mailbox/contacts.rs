//! The address book is shared across windows on disk. Suggestions carry the active account scope.
mod manager;
use super::{Mailbox, text};
use crate::{
    entities::contacts::Kind,
    features::contacts::{self, Directory},
};
use std::rc::Rc;
use zgui::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    People,
    Groups,
    Recent,
    Hidden,
}
#[derive(Clone)]
enum Edit {
    Person(Option<(String, i64)>),
    Group(Option<(String, i64)>),
}
#[derive(Clone, Copy)]
pub(super) struct Contacts {
    open: RwSignal<bool, LocalStorage>,
    pub(super) directory: RwSignal<Rc<Directory>, LocalStorage>,
    tab: RwSignal<Tab>,
    editing: RwSignal<Option<Edit>, LocalStorage>,
    name: RwSignal<String>,
    emails: RwSignal<String>,
    members: RwSignal<Vec<String>>,
    filter: RwSignal<String>,
    limit: RwSignal<usize>,
    busy: RwSignal<bool>,
    removing: RwSignal<bool>,
    notice: RwSignal<String>,
    request: RwSignal<u64>,
}
impl Contacts {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            directory: RwSignal::new_local(Rc::default()),
            tab: RwSignal::new(Tab::People),
            editing: RwSignal::new_local(None),
            name: RwSignal::new(String::new()),
            emails: RwSignal::new(String::new()),
            members: RwSignal::new(vec![]),
            filter: RwSignal::new(String::new()),
            limit: RwSignal::new(50),
            busy: RwSignal::new(false),
            removing: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            request: RwSignal::new(0),
        }
    }
    pub(super) fn refresh(self, mail: Mailbox) {
        self.request.update(|n| *n += 1);
        let request = self.request.get_untracked();
        let account = mail.account.get_value();
        mail.run_blocking(
            "Read contacts and recent recipients",
            move || contacts::load(&account),
            move |res| {
                if self.request.try_get_untracked() != Some(request) {
                    return;
                }
                match res {
                    Ok(dir) => self.directory.set(Rc::new(dir)),
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
    pub(super) fn show(self, mail: Mailbox) {
        self.switch(Tab::People);
        self.notice.set(String::new());
        self.open.set(true);
        self.refresh(mail);
    }
    fn switch(self, tab: Tab) {
        self.tab.set(tab);
        self.editing.set(None);
        self.filter.set(String::new());
        self.limit.set(50);
        self.removing.set(false);
    }
    fn edit(self, edit: Edit, name: String, emails: String, members: Vec<String>) {
        self.name.set(name);
        self.emails.set(emails);
        self.members.set(members);
        self.filter.set(String::new());
        self.limit.set(50);
        self.notice.set(String::new());
        self.removing.set(false);
        self.editing.set(Some(edit));
    }
    fn change(
        self,
        mail: Mailbox,
        work: impl FnOnce(&mut crate::entities::contacts::Book) -> anyhow::Result<()> + Send + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set(String::new());
        mail.run_blocking(
            "Update local contacts",
            move || work(&mut contacts::book()?),
            move |res| {
                if self.busy.try_get_untracked().is_none() {
                    return;
                }
                self.busy.set(false);
                match res {
                    Ok(()) => self.switch(self.tab.get_untracked()),
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
                self.refresh(mail);
            },
        );
    }
    pub(super) fn hide(self, mail: Mailbox, key: String) {
        let owner = contacts::scope(&mail.account.get_value());
        self.change(mail, move |db| db.hide(&owner, &key));
    }
    fn save(self, mail: Mailbox, remove: bool) {
        let Some(edit) = self.editing.get_untracked() else {
            return;
        };
        let name = self.name.get_untracked();
        let emails = self
            .emails
            .get_untracked()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let members = self.members.get_untracked();
        self.change(mail, move |db| {
            let (kind, old) = match &edit {
                Edit::Person(old) => (Kind::Person, old),
                Edit::Group(old) => (Kind::Group, old),
            };
            let previous = old.as_ref().map(|(id, r)| (id.as_str(), *r));
            if remove {
                if let Some((id, r)) = previous {
                    db.remove(kind, id, r)?;
                }
            } else {
                match kind {
                    Kind::Person => db.save_person(previous, &name, &emails)?,
                    Kind::Group => db.save_group(previous, &name, &members)?,
                };
            }
            Ok(())
        });
    }
}
