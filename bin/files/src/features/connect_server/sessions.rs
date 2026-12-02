//! Window-owned active remote session registry, disconnection, and credential removal.

use std::{cell::RefCell, collections::HashMap};

use gds::{
    app::Gds,
    service::remote::{Address, Session},
};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal};

use super::{
    ui::Connector,
    workflow::{Attempt, DialogState},
};

struct Connection {
    address: Address,
    session: Session,
}

pub(super) struct SessionRegistry {
    sessions: RefCell<HashMap<String, Connection>>,
    revision: RwSignal<u64, LocalStorage>,
}

impl SessionRegistry {
    pub(super) fn new() -> Self {
        Self {
            sessions: RefCell::new(HashMap::new()),
            revision: RwSignal::new_local(0),
        }
    }

    fn bump(&self) {
        self.revision.update(|rev| *rev = rev.wrapping_add(1));
    }

    fn get(&self, address: &Address) -> Option<Session> {
        let _ = self.revision.get();
        self.sessions
            .borrow()
            .get(&address.connection_key())
            .map(|connection| connection.session.clone())
    }

    fn list(&self) -> Vec<Address> {
        let _ = self.revision.get();
        let mut addresses = self
            .sessions
            .borrow()
            .values()
            .map(|connection| connection.address.clone())
            .collect::<Vec<_>>();
        addresses.sort_by(|a, b| a.uri().cmp(b.uri()));
        addresses
    }

    fn insert(&self, address: Address, session: Session) {
        self.sessions
            .borrow_mut()
            .insert(address.connection_key(), Connection { address, session });
        self.bump();
    }

    fn remove(&self, address: &Address) -> Option<Connection> {
        let removed = self.sessions.borrow_mut().remove(&address.connection_key());
        if removed.is_some() {
            self.bump();
        }
        removed
    }
}

impl Connector {
    pub fn session(&self, address: &Address) -> Option<Session> {
        self.0.sessions.get(address)
    }

    pub fn connections(&self) -> Vec<Address> {
        self.0.sessions.list()
    }

    pub fn forget_credentials(
        &self,
        address: Address,
        finished: impl FnOnce(Result<bool, String>) + 'static,
    ) {
        let finished = RefCell::new(Some(finished));
        self.0.owner.with(|| {
            let keyring = Gds::current().keyring();
            Gds::current().tasks().spawn_ui(
                "Forget remote credentials",
                async move { keyring.delete(&address).await },
                move |result| {
                    let outcome = result
                        .map_err(|error| error.to_string())
                        .and_then(|inner| inner.map_err(|error| error.to_string()));
                    let callback = finished.borrow_mut().take();
                    if let Some(callback) = callback {
                        callback(outcome);
                    }
                },
            );
        });
    }

    pub(super) fn connected(&self, address: Address, session: Session, attempt: Attempt) {
        self.0.sessions.insert(address.clone(), session);
        self.set_dialog(DialogState::Closed);
        (attempt.completed)(Ok(address));
    }

    pub fn disconnect(
        &self,
        address: Address,
        finished: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let Some(connection) = self.0.sessions.remove(&address) else {
            finished(Ok(()));
            return;
        };
        let finished = RefCell::new(Some(finished));
        self.0.owner.with(|| {
            Gds::current().tasks().spawn_ui(
                "Close remote session",
                async move { connection.session.close().await },
                move |result| {
                    let result = result
                        .map_err(|error| error.to_string())
                        .and_then(|inner| inner.map_err(|error| error.to_string()));
                    let callback = finished.borrow_mut().take();
                    if let Some(callback) = callback {
                        callback(result);
                    }
                },
            );
        });
    }
}
