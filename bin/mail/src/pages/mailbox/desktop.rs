//! Dispatch desktop opens to the current account workspace or a separate local document.
mod lifecycle;
use super::*;
use crate::entities::{
    desktop::{Request, Target},
    mailto::Mailto,
};
use crate::features::draft::checkpoints::Checkpoints;
use std::cell::Cell;
use std::cell::RefCell;
use tokio::sync::mpsc;

#[derive(Clone)]
pub(crate) struct Host(Rc<HostState>);
struct HostState {
    windows: Windows,
    services: WindowServices,
    checkpoints: Checkpoints,
    online: Cell<bool>,
    inbox_started: Cell<bool>,
    notices: tokio_util::sync::CancellationToken,
    capable: bool,
    stopping: Cell<bool>,
    window_count: Cell<usize>,
    background: tokio::sync::watch::Sender<bool>,
    main: RefCell<Option<(Mailbox, WindowHandle)>>,
    waiting: RefCell<Vec<Mailto>>,
    pending_error: RefCell<Option<String>>,
    arrival: RefCell<Option<crate::entities::inbox::notifications::Target>>,
    opening: std::cell::Cell<bool>,
    token: RefCell<String>,
    renderer: Renderer,
    account: RefCell<transport::Account>,
    title: String,
}
impl Host {
    pub(crate) fn new(
        title: String,
        renderer: Renderer,
        account: transport::Account,
        offline: bool,
        capable: bool,
        checkpoints: Checkpoints,
        services: WindowServices,
    ) -> Self {
        let (background, changes) = tokio::sync::watch::channel(false);
        let host = Self(Rc::new(HostState {
            services,
            checkpoints,
            online: Cell::new(!offline),
            inbox_started: Cell::new(false),
            notices: tokio_util::sync::CancellationToken::new(),
            capable,
            stopping: Cell::new(false),
            window_count: Cell::new(0),
            background,
            windows: use_windows(),
            main: RefCell::default(),
            waiting: RefCell::default(),
            pending_error: RefCell::default(),
            arrival: RefCell::default(),
            opening: std::cell::Cell::new(false),
            token: RefCell::default(),
            renderer,
            account: RefCell::new(account),
            title,
        }));
        host.bind_lifecycle(changes);
        host
    }
    fn current(&self) -> Option<(Mailbox, WindowHandle)> {
        self.0
            .main
            .borrow()
            .clone()
            .filter(|(mail, window)| window.is_open() && mail.status.try_get_untracked().is_some())
    }
    pub(super) fn attach(&self, mail: Mailbox) {
        let Some(window) = try_use_window() else {
            return;
        };
        *self.0.account.borrow_mut() = mail.account.get_value();
        *self.0.main.borrow_mut() = Some((mail, window.clone()));
        self.0.opening.set(false);
        for fields in self.0.waiting.take() {
            Self::compose(mail, fields);
        }
        if let Some(error) = self.0.pending_error.take() {
            mail.status.set(error);
        }
        if let Some(t) = self.0.arrival.take() {
            mail.locate_message(t.account, t.folder, t.epoch, t.uid);
        }
        let token = self.0.token.take();
        if !token.is_empty() {
            gds::ui::window::activate_with_token(&window, &token);
        }
    }
    fn compose(mail: Mailbox, fields: Mailto) {
        mail.prepare_compose();
        mail.draft.open_mailto(fields);
    }
    fn activate(&self, fields: Vec<Mailto>, token: String) {
        if self.0.stopping.get() {
            return;
        }
        if let Some((mail, window)) = self.current() {
            for f in fields {
                Self::compose(mail, f);
            }
            if token.is_empty() {
                window.focus();
            } else {
                gds::ui::window::activate_with_token(&window, &token);
            }
            return;
        }
        self.0.waiting.borrow_mut().extend(fields);
        if !token.is_empty() {
            *self.0.token.borrow_mut() = token;
        }
        if self.0.opening.replace(true) {
            return;
        }
        self.start_inbox();
        let host = self.opening_window();
        self.0.windows.open(
            gds::ui::window::workspace_options(
                self.0.title.clone(),
                Some("io.github.GanDesktop.Mail"),
            ),
            move || {
                Gds::current().appearance().install_window_sheet();
                host.track_window(true);
                let account = host.0.account.borrow().clone();
                workspace(
                    Rc::default(),
                    true,
                    !host.0.online.get(),
                    host.0.renderer.clone(),
                    account,
                    host.0.services,
                    Some(host.clone()),
                )
            },
        );
    }
    fn documents(&self, messages: Rc<Vec<Message>>, token: String) {
        let account = self.current().map_or_else(
            || self.0.account.borrow().clone(),
            |(mail, _)| mail.account.get_value(),
        );
        self.open_documents(messages, token, account);
    }

    pub(in crate::pages::mailbox) fn open_document(
        &self,
        message: Message,
        account: transport::Account,
    ) {
        self.open_documents(Rc::new(vec![message]), String::new(), account);
    }

    fn open_documents(
        &self,
        messages: Rc<Vec<Message>>,
        token: String,
        account: transport::Account,
    ) {
        if self.0.stopping.get() {
            return;
        }
        let title = if messages.len() == 1 {
            super::subject(&messages[0])
        } else {
            self.0.title.clone()
        };
        let renderer = self.0.renderer.clone();
        let host = self.opening_window();
        self.0.windows.open(
            gds::ui::window::workspace_options(title, Some("io.github.GanDesktop.Mail")),
            move || {
                Gds::current().appearance().install_window_sheet();
                host.track_window(false);
                if !token.is_empty()
                    && let Some(w) = try_use_window()
                {
                    gds::ui::window::activate_with_token(&w, &token);
                }
                workspace(
                    messages.clone(),
                    false,
                    true,
                    renderer.clone(),
                    account.clone(),
                    host.0.services,
                    None,
                )
            },
        );
    }
    pub(super) fn listen_for_arrivals(&self, hub: &crate::features::transport::monitor::Hub) {
        use crate::features::notifications::{self, Captions};
        let cancel = self.0.notices.clone();
        let (open, mut actions) = mpsc::channel(16);
        let labels = |translate: fn(&str) -> String| Captions {
            new_mail: translate("mail-desktop-new"),
            open: translate("mail-desktop-read"),
        };
        let (translations, words) = tokio::sync::watch::channel(labels(text));
        let language = zgui::reactive::RenderEffect::new(move |_| {
            translations.send_replace(labels(gds::i18n::text));
        });
        zgui::reactive::on_cleanup_local(move || drop(language));
        drop(Gds::current().tasks().scope().spawn_cancellable_named(
            "Desktop new mail notifications",
            notifications::run(
                hub.subscribe(),
                open,
                words,
                || Ok(crate::features::search::sources()?.into_keys().collect()),
                cancel.clone(),
            ),
        ));
        zgui::reactive::on_cleanup_local(move || cancel.cancel());
        let host = self.clone();
        drop(zgui::task::spawn_local(async move {
            while let Some((id, token)) = actions.recv().await {
                host.open_arrival(id, token).await;
            }
        }));
    }
    async fn open_arrival(&self, id: uuid::Uuid, token: String) {
        let result = Gds::current()
            .tasks()
            .scope()
            .spawn_blocking_named("Find the notified message", move || {
                crate::features::notifications::resolve(id)
            })
            .await;
        match result {
            Ok(Ok(Some(target))) => {
                if let Some((mail, _)) = self.current() {
                    self.activate(vec![], token);
                    mail.locate_message(target.account, target.folder, target.epoch, target.uid);
                } else {
                    self.0.arrival.replace(Some(target));
                    self.activate(vec![], token);
                }
            }
            _ => {
                let message = text("mail-desktop-missing");
                if let Some((mail, _)) = self.current() {
                    mail.status.set(message);
                } else {
                    self.0.pending_error.replace(Some(message));
                }
                self.activate(vec![], token);
            }
        }
    }
    async fn dispatch(&self, request: Request) {
        let mut drafts = Vec::new();
        let mut files = Vec::new();
        for target in request.targets {
            match target {
                Target::Compose(m) => drafts.push(m),
                Target::Document(p) => files.push(p),
                Target::Arrival(id) => {
                    self.open_arrival(id, request.token.clone()).await;
                    return;
                }
            }
        }
        if !drafts.is_empty() || files.is_empty() {
            self.activate(drafts, request.token.clone());
        }
        if files.is_empty() {
            return;
        }
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Open desktop mail documents",
            move || {
                files
                    .into_iter()
                    .map(|p| Message::load(&p).map_err(|e| format!("{}: {e}", p.display())))
                    .collect::<Vec<_>>()
            },
        );
        let Ok(loaded) = task.await else {
            return;
        };
        let mut messages = Vec::new();
        let mut errors = Vec::new();
        for value in loaded {
            match value {
                Ok(m) => messages.push(m),
                Err(e) => errors.push(e),
            }
        }
        if !messages.is_empty() {
            self.documents(Rc::new(messages), request.token);
        }
        if !errors.is_empty() {
            let error = errors.join("\n");
            if let Some((mail, _)) = self.current() {
                mail.status.set(error);
            } else {
                self.0.pending_error.replace(Some(error));
            }
            self.activate(Vec::new(), String::new());
        }
    }
    pub(crate) fn start(
        self,
        first: Request,
        receiver: Option<mpsc::Receiver<Request>>,
        samples: Rc<Vec<Message>>,
    ) {
        if !samples.is_empty()
            && first.targets.is_empty()
            && !self.0.account.borrow().has_incoming()
        {
            self.documents(samples, first.token);
            return;
        }
        drop(zgui::task::spawn_local(async move {
            self.dispatch(first).await;
            if let Some(mut rx) = receiver {
                while let Some(r) = rx.recv().await {
                    self.dispatch(r).await;
                }
            }
        }));
    }
}
