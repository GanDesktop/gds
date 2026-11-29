//! A profile change replaces the mailbox owner and keeps the application renderer.
use crate::features::transport::Account;
use zgui::{prelude::*, reactive::StoredValue};

#[derive(Clone, Copy)]
pub(super) struct Profiles {
    account: StoredValue<Account, LocalStorage>,
    pub(super) generation: RwSignal<u64>,
    pub(super) open: RwSignal<bool>,
    pub(super) new_account: RwSignal<bool>,
}

impl Profiles {
    pub(super) fn new(account: Account) -> Self {
        Self {
            account: StoredValue::new_local(account),
            generation: RwSignal::new(0),
            open: RwSignal::new(false),
            new_account: RwSignal::new(false),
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

    pub(super) fn activate(self, account: Account) {
        self.account.set_value(account);
        self.close();
        self.generation.update(|value| *value += 1);
    }
}
