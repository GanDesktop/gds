//! Present the shared folder tasks under the current window owner.
use super::{Mailbox, text};
use crate::features::{
    search,
    transport::monitor::{Hub, Phase, Preferences, Snapshot},
};
use anyhow::Result;
use gds::{
    app::Gds,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
        notifications::{Level, Report},
    },
};
use std::{collections::HashMap, sync::Arc};
use tokio_util::sync::CancellationToken;
use zgui::{
    prelude::*,
    reactive::{StoredValue, on_cleanup_local},
};

pub(super) type Shared = StoredValue<Arc<Hub>, LocalStorage>;
pub(super) fn service() -> Shared {
    let hub = Arc::new(Hub::new());
    let cancel = CancellationToken::new();
    drop(Gds::current().tasks().scope().spawn_cancellable_named(
        "Listen for network recovery and resume",
        crate::features::transport::monitor::system::listen(Arc::downgrade(&hub), cancel.clone()),
    ));
    let service = hub.clone();
    let tasks = Gds::current().tasks().scope();
    on_cleanup_local(move || {
        cancel.cancel();
        service.stop();
        drop(
            tasks.spawn_blocking_named("Finish mail synchronization workers", move || {
                service.join()
            }),
        );
    });
    StoredValue::new_local(hub)
}
#[derive(Clone, Copy)]
pub(super) struct Panel {
    hub: Shared,
    rows: RwSignal<Vec<Snapshot>, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
    notice: RwSignal<String>,
}
impl Panel {
    pub(super) fn shared(self) -> Shared {
        self.hub
    }
    pub(super) fn new(hub: Shared) -> Self {
        Self {
            hub,
            rows: RwSignal::new_local(vec![]),
            open: RwSignal::new_local(false),
            notice: RwSignal::new(String::new()),
        }
    }
    pub(super) fn show(self) {
        self.open.set(true);
    }
    pub(super) fn accounts(self, mail: Mailbox) {
        let hub = self.hub.get_value();
        let online = !mail.offline.get_untracked();
        mail.run_blocking(
            "Update monitored accounts",
            move || hub.reconcile(&search::sources()?, online),
            move |r| {
                if let Err(e) = r {
                    self.notice.set(e.to_string());
                }
            },
        );
    }
    pub(super) fn start(self, mail: Mailbox) {
        let hub = self.hub.get_value();
        let mut changes = hub.subscribe();
        let initial = hub.list();
        let mut completed = HashMap::new();
        for row in &initial {
            completed.insert(
                (row.key.clone(), row.folder.clone()),
                (row.account_revision, row.completed, row.arrivals),
            );
        }
        self.rows.set(initial);
        self.accounts(mail);
        drop(zgui::task::spawn_local(async move {
            while changes.changed().await.is_ok() {
                let rows = hub.list();
                let key = mail.account.with_value(|a| a.incoming_key().ok());
                let active = mail.active_folder.get_untracked();
                for row in &rows {
                    let id = (row.key.clone(), row.folder.clone());
                    let previous =
                        completed.insert(id, (row.account_revision, row.completed, row.arrivals));
                    let (last, arrivals) = previous
                        .filter(|(revision, _, _)| *revision == row.account_revision)
                        .map(|(_, last, arrivals)| (last, arrivals))
                        .unwrap_or_default();
                    let selected = Some(&row.key) == key.as_ref() && active == row.folder;
                    if row.completed > last {
                        mail.reminders.changed();
                        if row.arrivals > arrivals
                            && crate::features::workspace::allows(
                                &row.key,
                                crate::features::workspace::Notice::Arrivals,
                            )
                        {
                            let label = gds::t_untracked!(
                                "mail-sync-new",
                                account = row.account.clone(),
                                count = row.arrivals.saturating_sub(arrivals) as i64
                            );
                            Report::new(Level::Info, label).show();
                        }
                        if row.folder == "INBOX" {
                            mail.conversations.notify_account(mail, row.key.clone());
                        }
                        mail.sync_revision.update(|v| *v += 1);
                        if selected {
                            mail.refreshed_page(row.unavailable_pins.clone());
                        }
                    }
                    if selected
                        && matches!(
                            row.phase,
                            Phase::Offline
                                | Phase::Authentication
                                | Phase::Failed
                                | Phase::Cancelled
                        )
                    {
                        mail.fetching.set(false);
                        mail.status.set(
                            format!("{} · {}", text(state(row.phase)), row.detail)
                                .trim_end_matches(" · ")
                                .to_owned(),
                        );
                    }
                }
                self.rows.set(rows);
            }
        }));
    }
    pub(super) fn request(self, mail: Mailbox, before: Option<u32>) {
        let folder = mail.active_folder.get_untracked();
        mail.request_id();
        mail.status.set(text("mail-receiving"));
        let result = self
            .hub
            .with_value(|h| mail.account.with_value(|a| h.request(a, &folder, before)));
        if let Err(e) = result {
            mail.fetching.set(false);
            mail.status.set(e.to_string());
        }
    }
    fn outcome(self, r: Result<()>) {
        if let Err(e) = r {
            self.notice.set(e.to_string());
        }
    }
    fn row(self, mail: Mailbox, row: Snapshot) -> AnyView {
        let key = row.key.clone();
        let folder = row.folder.clone();
        let retry_key = key.clone();
        let retry_folder = folder.clone();
        let push_key = key.clone();
        let settings = row.preferences;
        let title = format!("{} · {}", row.account, row.folder);
        let mut detail = text(state(row.phase));
        if row.phase == Phase::Syncing {
            detail.push_str(&format!(
                " · {} · {}",
                row.current_folder,
                gds::t_untracked!(
                    "mail-sync-progress",
                    pages = i64::from(row.pages),
                    count = i64::from(row.examined)
                )
            ));
        }
        if let Some(t) = row.next_retry {
            detail.push_str(&format!(
                " · {}",
                gds::t_untracked!("mail-sync-next", time = time(t as i64))
            ));
        }
        let success = row
            .last_success
            .map(|t| gds::t_untracked!("mail-sync-last", time = time(t)))
            .unwrap_or_else(|| text("mail-sync-never"));
        let error = (!row.detail.is_empty())
            .then(|| AnyView::new(view! {text(class="mail-org-help"){{row.detail}}}));
        let push=(row.folder=="INBOX").then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{
            let hub=self.hub.get_value();let key=push_key.clone();
            mail.run_blocking("Configure automatic mail checks",move||hub.configure(&key,Preferences{push:!settings.push,..settings}),move|r|self.outcome(r));
        }){{text(if settings.push{"mail-sync-use-poll"}else{"mail-sync-use-idle"})}}}));
        AnyView::new(view! {column(class="mail-org-log-entry"){
            text(class="mail-list-subject"){{title}}
            text(a11y:role=zgui::vocab::Role::Status){{detail}}
            text(class="mail-org-help"){{success}}
            {error}
            row(class="mail-org-controls"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=row.phase==Phase::Cancelled,on:click=move |_|self.outcome(self.hub.with_value(|h|h.cancel(&key,&folder)))){{text("mail-sync-cancel")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{if mail.account.with_value(|a|a.incoming_key().is_ok_and(|key|key==retry_key)){mail.offline.set(false);}self.outcome(self.hub.with_value(|h|h.retry(&retry_key,&retry_folder)));}){{text("mail-sync-retry")}}
                {push}
            }
        }})
    }
    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        AnyView::new(
            view! {ModalDialog(open=self.open,size=DialogSize::Md){column(class="mail-folder-dialog"){
                DialogTitle {{text("mail-sync-tasks")}}
                scroll(class="mail-folder-scroll"){column{{move||self.rows.get().into_iter().map(|r|self.row(mail,r)).collect::<Vec<_>>()}}}
                {move||(!self.notice.get().is_empty()).then(||view!{text(a11y:role=zgui::vocab::Role::Alert){{move||self.notice.get()}}})}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)){{text("mail-folder-done")}}
            }}},
        )
    }
}
fn time(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}
fn state(phase: Phase) -> &'static str {
    match phase {
        Phase::Queued => "mail-sync-queued",
        Phase::Syncing => "mail-receiving",
        Phase::Negotiating => "mail-sync-negotiating",
        Phase::Idle => "mail-sync-idle",
        Phase::Polling => "mail-sync-polling",
        Phase::Ready => "mail-sync-ready",
        Phase::Offline => "mail-sync-disconnected",
        Phase::Failed => "mail-sync-failure",
        Phase::Authentication => "mail-sync-auth",
        Phase::Cancelled => "mail-sync-paused",
    }
}
