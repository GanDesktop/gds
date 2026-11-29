use std::{future::Future, path::PathBuf};

use anyhow::Result;
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    service::desktop::{Desktop, OpenMode, OpenOutcome},
    ui::dialog::{ConfirmDialogProps, DialogDecision},
};
use zgui::{
    prelude::*,
    reactive::{Owner, UnsyncCallback},
};
use zgui_ui_primitives::Binding;

use super::super::Mailbox;
use crate::features::message_files::{self, Export, Saved};

#[derive(Clone)]
struct Pending {
    file: Export,
    path: PathBuf,
}

#[derive(Clone, Copy)]
pub(crate) struct FileActions {
    status: RwSignal<String>,
    owner: StoredValue<Owner, LocalStorage>,
    pending: RwSignal<Option<Pending>, LocalStorage>,
    choosing: RwSignal<bool>,
}

impl FileActions {
    pub(crate) fn new(status: RwSignal<String>) -> Self {
        Self {
            status,
            owner: StoredValue::new_local(
                Owner::current().expect("message file actions have a window owner"),
            ),
            pending: RwSignal::new_local(None),
            choosing: RwSignal::new(false),
        }
    }

    pub(crate) fn run<T: Send + 'static>(
        self,
        name: &'static str,
        operation: impl Future<Output = Result<T>> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        let task = Gds::current().tasks().scope().spawn_named(name, operation);
        self.owner.with_value(|owner| {
            owner.with(|| {
                drop(zgui::task::spawn_local(async move {
                    match task
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(std::convert::identity)
                    {
                        Ok(value) => done(value),
                        Err(error) => {
                            self.choosing.set(false);
                            self.status
                                .set(format!("{} · {error:#}", text("mail-file-error")));
                        }
                    }
                }));
            })
        });
    }

    pub(super) fn save(self, file: Export) {
        if self.choosing.get_untracked() || self.pending.with_untracked(Option::is_some) {
            return;
        }
        self.choosing.set(true);
        let title = text("mail-save-as");
        let filename = file.name.clone();
        self.run(
            "Choose message export destination",
            message_files::choose(title, Some(filename)),
            move |chosen| {
                if let Some(path) = chosen {
                    self.write(Pending { file, path }, false);
                } else {
                    self.choosing.set(false);
                    self.status.set(text("mail-file-cancelled"));
                }
            },
        );
    }

    fn write(self, request: Pending, replace: bool) {
        let task_request = request.clone();
        let scope = Gds::current().tasks().scope();
        self.run(
            "Save message file",
            async move {
                scope
                    .spawn_blocking_named("Write message bytes", move || {
                        task_request.file.write(&task_request.path, replace)
                    })
                    .await?
            },
            move |result| {
                self.choosing.set(false);
                match result {
                    Saved::Written => self.status.set(if replace {
                        gds::t!(
                            "mail-file-replaced",
                            path = request.path.display().to_string()
                        )
                    } else {
                        gds::t!("mail-file-saved", path = request.path.display().to_string())
                    }),
                    Saved::Exists => self.pending.set(Some(request)),
                }
            },
        );
    }

    pub(crate) fn confirmation(self) -> AnyView {
        let pending = self.pending;
        let open = Binding::controlled(
            Signal::derive_local(move || pending.with(Option::is_some)),
            |_| {},
        );
        AnyView::new(view! {
            ConfirmDialog(open = open, title = text("mail-replace-title"),
                description = Signal::derive_local(move || pending.with(|p| p.as_ref().map(|r| r.path.display().to_string()).unwrap_or_default())),
                confirm_label = text("mail-replace"), cancel_label = text("mail-file-cancel"), destructive = true,
                on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                    let request = pending.try_update(Option::take).flatten();
                    if let Some(request) = request {
                        if decision.is_confirmed() { self.choosing.set(true); self.write(request, true); }
                        else { self.status.set(text("mail-file-cancelled")); }
                    }
                }))
        })
    }

    pub(super) fn open_attachment(self, file: Export) {
        self.open_with(file, OpenMode::ChooseApplication);
    }

    pub(super) fn open_calendar(self, file: Export) {
        self.open_with(file, OpenMode::DefaultApplication);
    }

    fn open_with(self, file: Export, mode: OpenMode) {
        let scope = Gds::current().tasks().scope();
        self.run(
            "Open attachment with a desktop application",
            async move {
                let path = scope
                    .spawn_blocking_named("Prepare attachment for viewing", move || {
                        file.external_path()
                    })
                    .await??;
                Ok(Desktop::new(scope).open_file(&path, mode).await?)
            },
            move |result| {
                self.status.set(text(match result {
                    OpenOutcome::Opened => "mail-file-opened",
                    OpenOutcome::Cancelled => "mail-file-cancelled",
                }))
            },
        );
    }
}

impl Mailbox {
    pub(crate) fn open_eml(self) {
        if self.files.choosing.get_untracked() {
            return;
        }
        let files = self.files;
        let Some(windows) = try_use_windows() else {
            files.status.set(text("mail-file-error"));
            return;
        };
        files.choosing.set(true);
        let title = text("mail-open-eml");
        let scope = Gds::current().tasks().scope();
        files.run(
            "Open EML document",
            async move {
                let Some(path) = message_files::choose(title, None).await? else {
                    return Ok(None);
                };
                let message = scope
                    .spawn_blocking_named("Read EML", move || {
                        crate::entities::message::Message::load(&path)
                    })
                    .await??;
                Ok(Some(message))
            },
            move |message| {
                files.choosing.set(false);
                let Some(message) = message else {
                    files.status.set(text("mail-file-cancelled"));
                    return;
                };
                self.open_document(windows, message);
                files.status.set(text("mail-file-opened"));
            },
        );
    }
    pub(super) fn open_document(
        self,
        windows: Windows,
        message: crate::entities::message::Message,
    ) {
        let options = gds::ui::window::workspace_options(super::super::subject(&message), None);
        let renderer = self.renderer.get_value();
        let account = self.account.get_value();
        let messages = std::rc::Rc::new(vec![message]);
        windows.open(options, move || {
            Gds::current().appearance().install_window_sheet();
            super::super::workspace(
                messages.clone(),
                false,
                true,
                renderer.clone(),
                account.clone(),
            )
        });
    }
}
