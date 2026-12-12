//! Explicitly invoked extension actions run in an account-bound native window.
mod view;
use super::Mailbox;
use crate::{
    entities::{
        extensions::{Headers, Package, Permission, Preview},
        message::Message,
    },
    features::{
        extensions::{self, Installed, Store},
        transport::{self, Account, Outgoing},
    },
};
use anyhow::{Context, Result};
use gds::{app::Gds, i18n::text_untracked as text};
use mailparse::MailHeaderMap;
use std::path::PathBuf;
use uuid::Uuid;
use zgui::prelude::*;

pub(super) fn headers(m: &Message) -> Headers {
    let h = mailparse::parse_headers(m.headers()).ok().map(|(h, _)| h);
    let one = h
        .as_ref()
        .is_some_and(|h| h.get_all_values("From").len() == 1);
    Headers {
        subject: m.subject.clone(),
        from: m.from.clone(),
        address: one.then(|| m.sender_address.clone()).flatten(),
        id: m.message_id.clone().unwrap_or_default(),
    }
}
#[derive(Clone)]
enum Review {
    Install(Vec<u8>, Package),
    Action {
        id: String,
        revision: i64,
        index: usize,
        preview: Preview,
        nonce: Uuid,
    },
}
#[derive(Clone, Copy)]
struct Panel {
    account: StoredValue<Account, LocalStorage>,
    selected: StoredValue<Option<Headers>, LocalStorage>,
    path: RwSignal<String, LocalStorage>,
    rows: RwSignal<Vec<Installed>>,
    review: RwSignal<Option<Review>>,
    busy: RwSignal<bool>,
    status: RwSignal<String>,
    status_error: RwSignal<bool>,
}
pub(super) fn show(mail: Mailbox, selected: Option<Headers>) {
    mail.workspace.show_extensions(mail, selected);
}

pub(super) fn settings_view(mail: Mailbox, selected: Option<Headers>) -> AnyView {
    let account = mail.account.get_value();
    let panel = Panel {
        account: StoredValue::new_local(account),
        selected: StoredValue::new_local(selected),
        path: RwSignal::new_local(String::new()),
        rows: RwSignal::new(vec![]),
        review: RwSignal::new(None),
        busy: RwSignal::new(false),
        status: RwSignal::new(String::new()),
        status_error: RwSignal::new(false),
    };
    panel.run(|_| Ok((None, String::new())));
    panel.view()
}
impl Panel {
    fn run(
        self,
        work: impl FnOnce(&mut Store) -> Result<(Option<Review>, String)> + Send + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.review.set(None);
        self.status_error.set(false);
        self.status.set(text("mail-ext-working"));
        let a = self.account.get_value();
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Mail extension",
            move || -> Result<_> {
                let scope = if a.has_incoming() || a.has_outgoing() {
                    a.profile_key().or_else(|_| a.sender_key())?
                } else {
                    "standalone-document".into()
                };
                let mut db = extensions::store(&scope)?;
                let result = work(&mut db);
                Ok((db.list()?, result))
            },
        );
        drop(zgui::task::spawn_local(async move {
            let answer = task
                .await
                .map_err(|e| anyhow::anyhow!(e.to_string()))
                .and_then(|r| r);
            if self.busy.try_get_untracked().is_none() {
                return;
            }
            self.busy.set(false);
            match answer {
                Ok((rows, res)) => {
                    self.rows.set(rows);
                    match res {
                        Ok((review, status)) => {
                            self.status_error.set(false);
                            self.status.set(status);
                            self.review.set(review);
                        }
                        Err(e) => {
                            self.status_error.set(true);
                            self.status.set(e.to_string());
                        }
                    }
                }
                Err(e) => {
                    self.status_error.set(true);
                    self.status.set(e.to_string());
                }
            }
        }));
    }
    fn choose(self) {
        if self.busy.get_untracked() {
            return;
        }
        let title = text("mail-ext-file");
        drop(zgui::task::spawn_local(async move {
            let Ok(req) = ashpd::desktop::file_chooser::SelectedFiles::open_file()
                .title(title.as_str())
                .multiple(false)
                .send()
                .await
            else {
                return;
            };
            if let Ok(answer) = req.response()
                && let Some(uri) = answer.uris().first()
                && let Ok(url) = url::Url::parse(uri.as_str())
                && let Ok(path) = url.to_file_path()
            {
                self.path.try_set(path.to_string_lossy().into_owned());
            }
        }));
    }
    fn review_package(self) {
        let p = PathBuf::from(self.path.get_untracked());
        self.run(move |_| {
            let bytes = extensions::read_manifest(&p)?;
            let pkg = Package::parse(&bytes)?;
            Ok((Some(Review::Install(bytes, pkg)), String::new()))
        });
    }
    fn set(self, row: &Installed, p: Option<Permission>, value: bool) {
        let id = row.package.id.clone();
        let rev = row.revision;
        self.run(move |db| {
            db.change(&id, rev, p, value)?;
            Ok((None, String::new()))
        });
    }
    fn preview(self, row: &Installed, index: usize) {
        let id = row.package.id.clone();
        let revision = row.revision;
        let h = self.selected.get_value();
        self.run(move |db| {
            let preview = db.preview(&id, revision, index, h.as_ref())?;
            Ok((
                Some(Review::Action {
                    id,
                    revision,
                    index,
                    preview,
                    nonce: Uuid::new_v4(),
                }),
                String::new(),
            ))
        });
    }
    fn confirm(self, r: Review) {
        let a = self.account.get_value();
        let h = self.selected.get_value();
        let installed = text("mail-ext-installed");
        let submitted = text("mail-ext-queued");
        let accepted = text("mail-ext-sent");
        self.run(move |db| match r {
            Review::Install(bytes, _) => {
                db.install(&bytes)?;
                Ok((None, installed))
            }
            Review::Action {
                id,
                revision,
                index,
                preview,
                nonce,
            } => {
                let Preview::Mail { to, subject, body } = &preview else {
                    anyhow::bail!("Preview a message before sending")
                };
                let source = format!("extension:{id}:{nonce}");
                let queued = db.confirm(&id, revision, index, h.as_ref(), &preview, || {
                    transport::queue_message(
                        &a,
                        &Outgoing {
                            to: to.clone(),
                            subject: subject.clone(),
                            plain: body.clone(),
                            cc: String::new(),
                            bcc: String::new(),
                            html: None,
                            attachments: vec![],
                            thread: Default::default(),
                            identity: None,
                            protection: Default::default(),
                        },
                        Some(&source),
                    )
                })?;
                let item = transport::submit_queued(&a, queued.id)
                    .context("Check the outbox for the confirmed message")?;
                Ok((
                    None,
                    if item.delivery == "accepted" {
                        accepted
                    } else {
                        format!("{submitted} · {}", item.delivery)
                    },
                ))
            }
        });
    }
}
