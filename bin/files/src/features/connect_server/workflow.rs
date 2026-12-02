//! Remote connection dialog state machine, host-key challenges, and credential workflow.

use std::{cell::RefCell, rc::Rc};

use gds::{
    app::Gds,
    i18n,
    service::{
        remote::{
            Address, ConnectOptions, Credentials, HostKeyChallenge, Protocol, Session, keyring,
        },
        task_manager::{Owner as TaskOwner, Scope},
    },
};
use tokio::sync::{mpsc, oneshot};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal};

use super::{
    model::{Intent, Request},
    sessions::SessionRegistry,
    ui::{
        Connector,
        form::{Form, InitialAuth},
    },
};

pub(super) type Completion = Rc<dyn Fn(Result<Address, String>)>;

#[derive(Clone)]
pub(super) struct Attempt {
    pub(super) intent: Intent,
    pub(super) completed: Completion,
}

#[derive(Clone)]
pub(super) struct Challenge {
    pub(super) changed: bool,
    pub(super) description: String,
    answer: Rc<RefCell<Option<oneshot::Sender<bool>>>>,
}

impl Challenge {
    fn answer(&self, trusted: bool) {
        let sender = self.answer.borrow_mut().take();
        if let Some(answer) = sender {
            let _ = answer.send(trusted);
        }
    }
}

#[derive(Clone)]
pub(super) enum DialogState {
    Closed,
    Form {
        form: Form,
        attempt: Attempt,
        error: Option<String>,
    },
    Connecting {
        address: Address,
        attempt: Attempt,
        form: Option<Form>,
        tasks: Rc<TaskOwner>,
        challenge: Option<Challenge>,
    },
}

impl DialogState {
    fn form(&self) -> Option<&Form> {
        match self {
            Self::Form { form, .. } => Some(form),
            Self::Connecting { form, .. } => form.as_ref(),
            Self::Closed => None,
        }
    }

    pub(super) fn is_modal_open(&self) -> bool {
        matches!(
            self,
            Self::Form { .. }
                | Self::Connecting {
                    challenge: Some(_),
                    ..
                }
        )
    }

    pub(super) fn is_host_key(&self) -> bool {
        matches!(
            self,
            Self::Connecting {
                challenge: Some(_),
                ..
            }
        )
    }
}

/// Exit animations only need the dialog labels, never the live input fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DepartingView {
    Form {
        intent: Intent,
        protocol: Option<Protocol>,
        error: Option<String>,
    },
    HostKey {
        changed: bool,
        description: String,
    },
}

impl DepartingView {
    fn from_dialog(state: &DialogState) -> Option<Self> {
        match state {
            DialogState::Form {
                form,
                attempt,
                error,
            } => Some(Self::Form {
                intent: attempt.intent,
                protocol: form.selected_protocol_untracked(),
                error: error.clone(),
            }),
            DialogState::Connecting {
                challenge: Some(challenge),
                ..
            } => Some(Self::HostKey {
                changed: challenge.changed,
                description: challenge.description.clone(),
            }),
            DialogState::Closed
            | DialogState::Connecting {
                challenge: None, ..
            } => None,
        }
    }

    fn is_host_key(&self) -> bool {
        matches!(self, Self::HostKey { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DepartingEntry {
    generation: u64,
    view: DepartingView,
}

pub(super) struct State {
    tasks: Scope,
    pub(super) owner: Owner,
    pub(super) dialog: RwSignal<DialogState, LocalStorage>,
    pub(super) departing_generation: RwSignal<u64, LocalStorage>,
    departing: RefCell<Option<DepartingEntry>>,
    pub(super) sessions: SessionRegistry,
}

impl State {
    pub(super) fn departing_generation(&self) -> u64 {
        self.departing_generation.try_get_untracked().unwrap_or(0)
    }

    fn advance_departing_generation(&self) {
        self.departing_generation
            .try_update(|generation| *generation = generation.wrapping_add(1));
    }

    fn set_departing(&self, view: DepartingView) {
        *self.departing.borrow_mut() = Some(DepartingEntry {
            generation: self.departing_generation(),
            view,
        });
    }

    pub(super) fn departing_view(&self) -> Option<DepartingView> {
        self.departing
            .borrow()
            .as_ref()
            .map(|entry| entry.view.clone())
    }

    pub(super) fn is_departing_host_key(&self) -> bool {
        self.departing
            .borrow()
            .as_ref()
            .is_some_and(|entry| entry.view.is_host_key())
    }

    pub(super) fn clear_departing_if_matching(&self, generation: u64) {
        let mut departing = self.departing.borrow_mut();
        if departing
            .as_ref()
            .is_some_and(|entry| entry.generation == generation)
        {
            *departing = None;
        }
    }
}

impl Connector {
    pub fn new(tasks: Scope) -> Self {
        Self(Rc::new(State {
            tasks,
            owner: Owner::current().expect("connector belongs to a window"),
            dialog: RwSignal::new_local(DialogState::Closed),
            departing_generation: RwSignal::new_local(0),
            departing: RefCell::new(None),
            sessions: SessionRegistry::new(),
        }))
    }

    pub(super) fn set_dialog(&self, next: DialogState) {
        let current = self.0.dialog.get_untracked();
        if !current.is_modal_open() && next.is_modal_open() {
            self.0.advance_departing_generation();
        }
        if let Some(snapshot) = DepartingView::from_dialog(&current) {
            self.0.set_departing(snapshot);
        }
        if let Some(snapshot) = DepartingView::from_dialog(&next) {
            self.0.set_departing(snapshot);
        }
        let leaving_form = current.form().filter(|old| next.form() != Some(*old));
        self.0.dialog.set(next);
        if let Some(old_form) = leaving_form {
            old_form.dispose();
        }
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.0.dialog.get(), DialogState::Connecting { .. })
    }

    pub fn is_connecting_untracked(&self) -> bool {
        matches!(
            self.0.dialog.get_untracked(),
            DialogState::Connecting { .. }
        )
    }

    pub fn pending(&self) -> Option<(Address, Intent)> {
        match self.0.dialog.get() {
            DialogState::Connecting {
                address, attempt, ..
            } => Some((address, attempt.intent)),
            _ => None,
        }
    }

    pub fn pending_untracked(&self) -> Option<(Address, Intent)> {
        match self.0.dialog.get_untracked() {
            DialogState::Connecting {
                address, attempt, ..
            } => Some((address, attempt.intent)),
            _ => None,
        }
    }

    pub fn prompt(
        &self,
        address: Option<Address>,
        intent: Intent,
        completed: impl Fn(Result<Address, String>) + 'static,
    ) {
        if !matches!(self.0.dialog.get_untracked(), DialogState::Closed) {
            completed(Err(i18n::text_untracked("remote-task-running")));
            return;
        }
        let attempt = Attempt {
            intent,
            completed: Rc::new(completed),
        };
        if intent == Intent::Open
            && let Some(address) = address
        {
            self.begin_with_saved(address, attempt);
            return;
        }
        self.open_form(address, None, false, None, attempt, None);
    }

    pub(super) fn open_form(
        &self,
        address: Option<Address>,
        keyring_available: Option<bool>,
        has_saved: bool,
        initial_auth: Option<InitialAuth>,
        attempt: Attempt,
        error: Option<String>,
    ) {
        let should_probe = keyring_available.is_none();
        self.0.owner.with(|| {
            let form = Form::new(address, keyring_available, has_saved, initial_auth);
            self.set_dialog(DialogState::Form {
                form: form.clone(),
                attempt,
                error,
            });
            if should_probe {
                let probe_form = form;
                Gds::current().tasks().spawn_ui(
                    "Probe system keyring availability",
                    async move { keyring::is_available().await },
                    move |result| {
                        if let Ok(available) = result {
                            probe_form.set_keyring_available(available);
                        }
                    },
                );
            }
        });
    }

    pub(super) fn forget_form_credentials(&self) {
        let DialogState::Form { form, .. } = self.0.dialog.get_untracked() else {
            return;
        };
        let Some(address) = form
            .saved_address()
            .or_else(|| form.request().ok().map(|req| req.address))
        else {
            return;
        };
        let weak = Rc::downgrade(&self.0);
        self.forget_credentials(address, move |result| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(_) => {
                    form.set_has_saved(false);
                    state.dialog.update(|dialog| {
                        if let DialogState::Form {
                            form: current,
                            error,
                            ..
                        } = dialog
                            && *current == form
                        {
                            *error = None;
                        }
                    });
                }
                Err(message) => {
                    state.dialog.update(|dialog| {
                        if let DialogState::Form {
                            form: current,
                            error,
                            ..
                        } = dialog
                            && *current == form
                        {
                            *error = Some(message);
                        }
                    });
                }
            }
        });
    }

    pub fn cancel(&self) {
        let current = self.0.dialog.get_untracked();
        self.set_dialog(DialogState::Closed);
        let attempt = match current {
            DialogState::Closed => return,
            DialogState::Form { attempt, .. } => attempt,
            DialogState::Connecting {
                tasks,
                challenge,
                attempt,
                ..
            } => {
                if let Some(challenge) = challenge {
                    challenge.answer(false);
                }
                tasks.cancel();
                attempt
            }
        };
        (attempt.completed)(Err(String::new()));
    }

    pub(super) fn confirm_action(&self) {
        match self.0.dialog.get_untracked() {
            DialogState::Form { .. } => self.submit(),
            DialogState::Connecting {
                challenge: Some(challenge),
                ..
            } => {
                challenge.answer(true);
                let current = self.0.dialog.get_untracked();
                if let Some(snapshot) = DepartingView::from_dialog(&current) {
                    self.0.set_departing(snapshot);
                }
                self.0.dialog.update(|dialog| {
                    if let DialogState::Connecting { challenge, .. } = dialog {
                        *challenge = None;
                    }
                });
            }
            DialogState::Closed
            | DialogState::Connecting {
                challenge: None, ..
            } => {}
        }
    }

    pub(super) fn submit(&self) {
        let DialogState::Form { form, attempt, .. } = self.0.dialog.get_untracked() else {
            return;
        };
        match form.request() {
            Ok(request) => self.begin(form, request, attempt),
            Err(error) => self.set_dialog(DialogState::Form {
                form,
                attempt,
                error: Some(i18n::text_untracked(error.label())),
            }),
        }
    }

    fn known_hosts_path() -> Option<std::path::PathBuf> {
        let dirs = directories::BaseDirs::new()?;
        Some(
            dirs.state_dir()
                .unwrap_or(dirs.data_local_dir())
                .join("gds/files/known_hosts"),
        )
    }

    fn start_connecting(
        &self,
        address: &Address,
        attempt: &Attempt,
        form: Option<Form>,
    ) -> (Rc<TaskOwner>, mpsc::Sender<HostKeyChallenge>) {
        let tasks = Rc::new(self.0.tasks.named_child("Remote connection"));
        let weak = Rc::downgrade(&self.0);
        let challenge_tasks = tasks.clone();
        let (sender, receiver) = mpsc::channel::<HostKeyChallenge>(1);
        self.0.owner.with(|| {
            zgui::tokio::spawn_receiver(receiver, move |challenge| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let incoming = Challenge {
                    changed: challenge.changed,
                    description: format!(
                        "{}:{}\n{}",
                        challenge.host, challenge.port, challenge.fingerprint
                    ),
                    answer: Rc::new(RefCell::new(Some(challenge.answer))),
                };
                let mut reopening = false;
                let mut next_snapshot = None;
                state.dialog.update(|dialog| {
                    if let DialogState::Connecting {
                        tasks,
                        challenge: pending,
                        ..
                    } = dialog
                        && Rc::ptr_eq(tasks, &challenge_tasks)
                    {
                        reopening = pending.is_none();
                        *pending = Some(incoming);
                        next_snapshot = DepartingView::from_dialog(dialog);
                    }
                });
                if let Some(snapshot) = next_snapshot {
                    if reopening {
                        state.advance_departing_generation();
                    }
                    state.set_departing(snapshot);
                }
            });
        });
        self.set_dialog(DialogState::Connecting {
            address: address.clone(),
            attempt: attempt.clone(),
            form,
            tasks: tasks.clone(),
            challenge: None,
        });
        (tasks, sender)
    }

    fn begin_with_saved(&self, address: Address, attempt: Attempt) {
        enum AutoConnect {
            Connected(Session),
            NeedsForm {
                keyring_available: bool,
                has_saved: bool,
                initial_auth: Option<InitialAuth>,
                auth_failed: bool,
            },
            Failed(String),
        }

        let Some(known_hosts) = Self::known_hosts_path() else {
            let err = i18n::text_untracked("remote-state-unavailable");
            self.set_dialog(DialogState::Closed);
            (attempt.completed)(Err(err));
            return;
        };
        let (tasks, sender) = self.start_connecting(&address, &attempt, None);
        let destination = address.clone();
        let active_tasks: Scope = (*tasks).clone();
        let weak = Rc::downgrade(&self.0);

        let connect_scope = active_tasks.clone();
        let work = active_tasks.spawn_cancellable_named("Connect to remote server", async move {
            if !keyring::is_available().await {
                return AutoConnect::NeedsForm {
                    keyring_available: false,
                    has_saved: false,
                    initial_auth: None,
                    auth_failed: false,
                };
            }
            let saved = match keyring::lookup(&destination).await {
                Ok(Some(saved)) => saved,
                Ok(None) => {
                    return AutoConnect::NeedsForm {
                        keyring_available: true,
                        has_saved: false,
                        initial_auth: None,
                        auth_failed: false,
                    };
                }
                Err(keyring::Error::Dismissed) => {
                    return AutoConnect::NeedsForm {
                        keyring_available: true,
                        has_saved: true,
                        initial_auth: None,
                        auth_failed: false,
                    };
                }
                Err(keyring::Error::Unavailable) => {
                    return AutoConnect::NeedsForm {
                        keyring_available: false,
                        has_saved: false,
                        initial_auth: None,
                        auth_failed: false,
                    };
                }
                Err(err) => {
                    tracing::warn!("remote keyring lookup failed: {err}");
                    return AutoConnect::NeedsForm {
                        keyring_available: true,
                        has_saved: false,
                        initial_auth: None,
                        auth_failed: false,
                    };
                }
            };
            let initial_auth = if let Some(path) = saved.private_key.as_ref() {
                Some(InitialAuth::Key {
                    path: path.to_string_lossy().into_owned(),
                })
            } else if !saved.password.is_empty() {
                Some(InitialAuth::Password)
            } else {
                None
            };
            match Session::connect(
                &connect_scope,
                &destination,
                ConnectOptions {
                    credentials: saved,
                    known_hosts,
                },
                sender,
            )
            .await
            {
                Ok(session) => AutoConnect::Connected(session),
                Err(gds::service::remote::Error::Authentication) => AutoConnect::NeedsForm {
                    keyring_available: true,
                    has_saved: true,
                    initial_auth,
                    auth_failed: true,
                },
                Err(error) => AutoConnect::Failed(error.to_string()),
            }
        });

        self.0.owner.with(|| {
            Gds::current().tasks().deliver_ui(work, move |result| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let connector = Connector(state);
                let current = connector.0.dialog.get_untracked();
                if !matches!(
                    &current,
                    DialogState::Connecting { tasks: active, .. } if Rc::ptr_eq(active, &tasks)
                ) {
                    return;
                }
                let outcome = result.map_err(|error| error.to_string());
                match outcome {
                    Ok(AutoConnect::Connected(session)) => {
                        connector.connected(address, session, attempt);
                    }
                    Ok(AutoConnect::NeedsForm {
                        keyring_available,
                        has_saved,
                        initial_auth,
                        auth_failed,
                    }) => {
                        let error =
                            auth_failed.then(|| i18n::text_untracked("remote-saved-auth-failed"));
                        connector.open_form(
                            Some(address),
                            Some(keyring_available),
                            has_saved,
                            initial_auth,
                            attempt,
                            error,
                        );
                    }
                    Ok(AutoConnect::Failed(message)) | Err(message) => {
                        connector.set_dialog(DialogState::Closed);
                        (attempt.completed)(Err(message));
                    }
                }
            });
        });
    }

    fn begin(&self, form: Form, request: Request, attempt: Attempt) {
        let Some(known_hosts) = Self::known_hosts_path() else {
            self.set_dialog(DialogState::Form {
                form,
                attempt,
                error: Some(i18n::text_untracked("remote-state-unavailable")),
            });
            return;
        };
        let Request {
            address: destination,
            credentials,
            remember,
        } = request;
        let keyring = Gds::current().keyring();
        let credentials_to_save = remember
            .then(|| credentials.clone())
            .filter(Credentials::has_secret);
        let (tasks, sender) = self.start_connecting(&destination, &attempt, Some(form));

        let intent = attempt.intent;
        let active_tasks: Scope = (*tasks).clone();
        let weak = Rc::downgrade(&self.0);

        let connect_scope = active_tasks.clone();
        let work = active_tasks.spawn_cancellable_named("Connect to remote server", async move {
            let session = Session::connect(
                &connect_scope,
                &destination,
                ConnectOptions {
                    credentials,
                    known_hosts,
                },
                sender,
            )
            .await?;
            if intent == Intent::Add {
                session.list(&destination).await?;
            }
            if let Some(to_save) = credentials_to_save
                && let Err(err) = keyring.store(&destination, &to_save).await
            {
                tracing::warn!("failed to store remote credentials in system keyring: {err}");
            }
            Ok::<_, gds::service::remote::Error>(session)
        });

        self.0.owner.with(|| {
            Gds::current().tasks().deliver_ui(work, move |result| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let outcome = result
                    .map_err(|error| error.to_string())
                    .and_then(|inner| inner.map_err(|error| error.to_string()));
                Connector(state).finish_submission(&tasks, outcome);
            });
        });
    }

    fn finish_submission(&self, tasks: &Rc<TaskOwner>, result: Result<Session, String>) {
        let DialogState::Connecting {
            address,
            attempt,
            tasks: active,
            form: Some(form),
            ..
        } = self.0.dialog.get_untracked()
        else {
            return;
        };
        if !Rc::ptr_eq(&active, tasks) {
            return;
        }
        match result {
            Ok(session) => self.connected(address, session, attempt),
            Err(message) => self.set_dialog(DialogState::Form {
                form,
                attempt,
                error: Some(message),
            }),
        }
    }
}
