//! The address book is shared across windows on disk. Suggestions carry the active account scope.
mod manager;
mod remote;
use super::{Mailbox, Subpage, text};
use crate::{
    entities::{contacts::Kind, mailto::Mailto},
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
    Remote,
}

#[derive(Clone)]
enum Edit {
    Person(Option<(String, i64)>),
    Group(Option<(String, i64)>),
}

#[derive(Clone, Copy)]
pub(super) struct Contacts {
    remote: remote::Panel,
    pub(super) directory: RwSignal<Rc<Directory>, LocalStorage>,
    tab: RwSignal<Tab>,
    selected: RwSignal<Option<String>, LocalStorage>,
    editing: RwSignal<Option<Edit>, LocalStorage>,
    name: RwSignal<String>,
    emails: RwSignal<String>,
    members: RwSignal<Vec<String>>,
    filter: RwSignal<String>,
    member_filter: RwSignal<String>,
    limit: RwSignal<usize>,
    busy: RwSignal<bool>,
    removing: RwSignal<bool>,
    notice: RwSignal<String>,
    request: RwSignal<u64>,
}

pub(super) fn avatar_initial(label: &str) -> String {
    label
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned())
}

impl Contacts {
    pub(super) fn new() -> Self {
        Self {
            remote: remote::Panel::new(),
            directory: RwSignal::new_local(Rc::default()),
            tab: RwSignal::new(Tab::People),
            selected: RwSignal::new_local(None),
            editing: RwSignal::new_local(None),
            name: RwSignal::new(String::new()),
            emails: RwSignal::new(String::new()),
            members: RwSignal::new(vec![]),
            filter: RwSignal::new(String::new()),
            member_filter: RwSignal::new(String::new()),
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
        mail.tasks.run_blocking(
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

    pub(super) fn start_directories(self, mail: Mailbox) {
        let running = RwSignal::new(false);
        let tick = move || {
            if mail.offline.get_untracked() || running.get_untracked() {
                return;
            }
            let account = mail.account.get_value();
            running.set(true);
            mail.tasks.run_blocking(
                "Synchronize CardDAV directories",
                move || {
                    let owner = contacts::scope(&account);
                    let sources = contacts::book()?.dav_sources(&owner)?;
                    let mut errors = Vec::new();
                    for source in &sources {
                        if !source.blocked
                            && let Err(error) =
                                contacts::carddav::synchronize(&owner, &source.id, &|cmd| {
                                    account.configure_network(cmd)
                                })
                        {
                            errors.push(format!("{} · {error:#}", source.label));
                        }
                    }
                    Ok((!sources.is_empty(), errors))
                },
                move |result| {
                    if running.try_get_untracked().is_none() {
                        return;
                    }
                    running.set(false);
                    if let Ok((true, errors)) = result {
                        self.refresh(mail);
                        if mail.subpage_untracked() == Some(Subpage::Contacts) && !errors.is_empty()
                        {
                            self.notice.set(errors.join("\n"));
                        }
                    }
                },
            );
        };
        let online = zgui::reactive::RenderEffect::new(move |_: Option<bool>| {
            let active = !mail.offline.get();
            if active {
                tick();
            }
            active
        });
        let timer = zgui::view::time::set_interval(std::time::Duration::from_secs(300), tick);
        zgui::reactive::on_cleanup_local(move || {
            drop(online);
            drop(timer);
        });
    }

    pub(super) fn show(self, mail: Mailbox) {
        if mail.subpage_untracked() == Some(Subpage::Contacts) {
            return;
        }
        self.switch(Tab::People);
        self.notice.set(String::new());
        mail.open_subpage(Subpage::Contacts);
        self.refresh(mail);
    }

    fn switch(self, tab: Tab) {
        self.remote.reset();
        self.tab.set(tab);
        self.selected.set(None);
        self.editing.set(None);
        self.filter.set(String::new());
        self.member_filter.set(String::new());
        self.limit.set(50);
        self.removing.set(false);
    }

    fn select_item(self, id: String) {
        self.editing.set(None);
        self.removing.set(false);
        self.notice.set(String::new());
        self.selected.set(Some(id));
    }

    fn edit(self, edit: Edit, name: String, emails: String, members: Vec<String>) {
        self.name.set(name);
        self.emails.set(emails);
        self.members.set(members);
        self.member_filter.set(String::new());
        self.notice.set(String::new());
        self.removing.set(false);
        self.editing.set(Some(edit));
    }

    fn compose_to(self, mail: Mailbox, to: String) {
        if to.trim().is_empty() {
            return;
        }
        mail.prepare_compose();
        mail.draft.open_mailto(Mailto {
            to,
            ..Default::default()
        });
    }

    fn change(
        self,
        mail: Mailbox,
        work: impl FnOnce(&mut crate::entities::contacts::Book) -> anyhow::Result<Option<String>>
        + Send
        + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set(String::new());
        mail.tasks.run_blocking(
            "Update local contacts",
            move || work(&mut contacts::book()?),
            move |res| {
                if self.busy.try_get_untracked().is_none() {
                    return;
                }
                self.busy.set(false);
                match res {
                    Ok(next_selected) => {
                        self.editing.set(None);
                        self.removing.set(false);
                        self.selected.set(next_selected);
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
                self.refresh(mail);
            },
        );
    }

    pub(super) fn hide(self, mail: Mailbox, key: String) {
        let owner = contacts::scope(&mail.account.get_value());
        self.change(mail, move |db| {
            db.hide(&owner, &key)?;
            Ok(None)
        });
    }

    fn remove_entry(self, mail: Mailbox, kind: Kind, id: String, revision: i64) {
        self.change(mail, move |db| {
            db.remove(kind, &id, revision)?;
            Ok(None)
        });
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
                Ok(None)
            } else {
                let saved_id = match kind {
                    Kind::Person => db.save_person(previous, &name, &emails)?,
                    Kind::Group => db.save_group(previous, &name, &members)?,
                };
                Ok(Some(saved_id))
            }
        });
    }
}
