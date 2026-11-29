//! A profile change replaces the mailbox owner and keeps the application renderer.
use crate::features::transport::Account;
use zgui::{prelude::*, reactive::StoredValue};

#[derive(Clone, Copy)]
pub(super) struct Profiles {
    notice: StoredValue<Option<String>>,
    account: StoredValue<Account, LocalStorage>,
    pub(super) generation: RwSignal<u64>,
    pub(super) open: RwSignal<bool>,
    pub(super) previous_search: RwSignal<Option<super::search::Bookmark>, LocalStorage>,
    pending: StoredValue<Option<(String, u32, u32)>, LocalStorage>,
    pub(super) new_account: RwSignal<bool>,
}

impl Profiles {
    pub(super) fn new(account: Account) -> Self {
        Self {
            notice: StoredValue::new(None),
            account: StoredValue::new_local(account),
            generation: RwSignal::new(0),
            open: RwSignal::new(false),
            new_account: RwSignal::new(false),
            pending: StoredValue::new_local(None),
            previous_search: RwSignal::new_local(None),
        }
    }

    pub(super) fn current(self) -> Account {
        self.account.get_value()
    }

    pub(super) fn show(self, new_account: bool) {
        self.new_account.set(new_account);
        self.open.set(true);
    }

    pub(super) fn close(self) {
        self.open.set(false);
    }

    pub(super) fn take_target(self) -> Option<(String, u32, u32)> {
        let target = self.pending.get_value();
        self.pending.set_value(None);
        target
    }

    pub(super) fn navigate(self, account: Account, folder: String, epoch: u32, uid: u32) {
        self.pending.set_value(Some((folder, epoch, uid)));
        self.switch_to(account);
    }

    pub(super) fn take_notice(self) -> Option<String> {
        let notice = self.notice.get_value();
        self.notice.set_value(None);
        notice
    }

    pub(super) fn show_after_switch(self, account: Account, notice: String) {
        self.notice.set_value(Some(notice));
        self.activate(account);
        self.show(false);
    }

    pub(super) fn activate(self, account: Account) {
        self.pending.set_value(None);
        self.previous_search.set(None);
        self.switch_to(account);
    }

    fn switch_to(self, account: Account) {
        self.account.set_value(account);
        self.close();
        self.generation.update(|value| *value += 1);
    }
}
