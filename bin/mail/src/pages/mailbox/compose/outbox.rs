use super::*;
use crate::entities::outbox::{Attempt, Item};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    page::{ContentPageProps, PageHeaderProps, PageTitleProps},
};

#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct QueueView {
    pub open: RwSignal<bool>,
    rows: RwSignal<Vec<Item>, LocalStorage>,
    selected: RwSignal<Option<Uuid>>,
    history: RwSignal<Vec<Attempt>, LocalStorage>,
    busy: RwSignal<bool>,
    pending: RwSignal<Vec<(Action, Option<Uuid>)>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    List,
    Flush,
    Submit,
    Retry,
    Archive,
    Check,
}
impl QueueView {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new(false),
            rows: RwSignal::new_local(vec![]),
            selected: RwSignal::new(None),
            history: RwSignal::new_local(vec![]),
            busy: RwSignal::new(false),
            pending: RwSignal::new(Vec::new()),
        }
    }
    pub(in crate::pages::mailbox) fn show(self, mail: Mailbox) {
        self.show_item(mail, None);
    }
    pub(super) fn show_item(self, mail: Mailbox, id: Option<Uuid>) {
        mail.draft.visible.set(true);
        self.open.set(true);
        self.selected.set(id);
        self.history.set(Vec::new());
        self.run(mail, Action::List, id);
    }
    pub(in crate::pages::mailbox) fn reconnect(self, mail: Mailbox) {
        if mail.account.with_value(|a| a.has_outgoing()) {
            self.run(mail, Action::Flush, None);
        }
    }
    pub(super) fn accepted_sources(self) -> Vec<String> {
        self.rows.with_untracked(|rows| {
            rows.iter()
                .filter(|r| r.delivery == "accepted")
                .filter_map(|r| r.source.clone())
                .collect()
        })
    }
    pub(in crate::pages::mailbox) fn restore_offline(self, mail: Mailbox) {
        if mail.account.with_value(|a| a.has_outgoing()) {
            self.run(mail, Action::List, None);
        }
    }
    fn run(self, mail: Mailbox, action: Action, id: Option<Uuid>) {
        if self.busy.get_untracked() {
            self.pending.update(|pending| {
                if !pending.contains(&(action, id)) {
                    pending.push((action, id));
                }
            });
            return;
        }
        self.busy.set(true);
        let account = mail.account.get_value();
        let selected = id.or_else(|| self.selected.get_untracked());
        let drafts = mail.draft.store.get_untracked();
        mail.run_blocking(
            "Update mail outbox",
            move || {
                match (action, id) {
                    (Action::Flush, _) => {
                        transport::flush_outbox(&account)?;
                    }
                    (Action::Submit, Some(id)) => {
                        transport::submit_queued(&account, id)?;
                    }
                    (Action::Retry, Some(id)) => {
                        transport::retry_delivery(&account, id)?;
                    }
                    (Action::Archive, Some(id)) => {
                        transport::retry_archive(&account, id)?;
                    }
                    (Action::Check, Some(id)) => {
                        transport::reconcile_delivery(&account, id)?;
                    }
                    _ => {}
                }
                let rows = transport::outbox_items(&account)?;
                let mut cleared = Vec::new();
                if rows
                    .iter()
                    .any(|r| r.delivery == "accepted" && r.source.is_some())
                {
                    let drafts = match drafts {
                        Some(drafts) => drafts,
                        None => Arc::new(
                            Store::open(
                                &data_dir()?,
                                account.incoming_key().ok().as_deref(),
                                Some(&account.sender_key()?),
                            )?
                            .0,
                        ),
                    };
                    for source in rows
                        .iter()
                        .filter(|r| r.delivery == "accepted")
                        .filter_map(|r| r.source.as_deref())
                    {
                        if drafts.acknowledge_source(source)? {
                            cleared.push(source.to_string());
                        }
                    }
                }
                let history = selected
                    .map(|id| transport::outbox_attempts(&account, id))
                    .transpose()?
                    .unwrap_or_default();
                Ok((rows, history, cleared))
            },
            move |r| {
                self.busy.set(false);
                match r {
                    Ok((rows, history, cleared)) => {
                        mail.draft.remove_sources(&cleared);
                        self.rows.set(rows);
                        if self.selected.get_untracked() == selected {
                            self.history.set(history);
                        }
                    }
                    Err(e) => mail.status.set(e.to_string()),
                }
                let next = self
                    .pending
                    .try_update(|queue| (!queue.is_empty()).then(|| queue.remove(0)))
                    .flatten();
                if let Some((action, id)) = next {
                    self.run(mail, action, id);
                }
            },
        );
    }
    pub(super) fn view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {ContentPage(class="mail-compose-page"){
            PageHeader(class="mail-compose-header"){
                PageTitle(){{text("mail-outbox")}}
                Button(icon=gds::ui::IconName::RefreshCw,size=ButtonSize::Sm,
                    disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.run(mail,Action::Flush,None)){{text("mail-outbox-process")}}
            }
            column(class="mail-compose-drafts"){
                {move || {
                    let rows=self.rows.get(); let selected=self.selected.get();
                    if rows.is_empty(){return vec![AnyView::new(view!{text(class="mail-compose-hint"){{text("mail-outbox-empty")}}})];}
                    rows.into_iter().map(|item|{
                        let id=item.id;let title=if item.subject.is_empty(){text("mail-no-subject")}else{item.subject.clone()};
                        let status=describe(&item);let open=selected==Some(id);
                        AnyView::new(view!{column(class="mail-queue-entry"){
                            Button(variant=ButtonVariant::Ghost,class="mail-compose-draft-row",on:click=move |_|{
                                self.selected.set(Some(id));self.history.set(Vec::new());self.run(mail,Action::List,Some(id));
                            }){column(class="mail-compose-draft-summary"){text{{title}} text(class="mail-compose-hint"){{status}}}}
                            {open.then(||self.details(mail,item))}
                        }})
                    }).collect::<Vec<_>>()
                }}
            }
        }})
    }
    fn details(self, mail: Mailbox, item: Item) -> AnyView {
        let mut actions = Vec::new();
        if item.delivery == "queued" {
            actions.push((Action::Submit, "mail-outbox-submit"));
        }
        if matches!(item.delivery.as_str(), "rejected" | "partial" | "deferred") {
            actions.push((Action::Retry, "mail-outbox-retry"));
        }
        if item.archive == "pending" {
            actions.push((Action::Archive, "mail-outbox-archive"));
        }
        if item.delivery == "unknown" || item.archive == "unknown" {
            actions.push((Action::Check, "mail-outbox-check"));
        }
        let policy = format!(
            "{} · {} {}",
            text("mail-outbox-copy-policy"),
            text(&format!(
                "mail-copy-policy-{}",
                match item.policy {
                    crate::entities::outbox::Policy::Unconfigured => "unconfigured",
                    crate::entities::outbox::Policy::Append => "append",
                    crate::entities::outbox::Policy::Server => "server",
                }
            )),
            item.folder.unwrap_or_default()
        );
        let id = item.id;
        let notes = [item.detail, item.archive_detail]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let recipients = item
            .recipients
            .into_iter()
            .map(|r| {
                let label = format!(
                    "{} · {} {}",
                    r.address,
                    text(&format!("mail-queue-{}", r.state)),
                    r.code.map(|n| n.to_string()).unwrap_or_default()
                );
                view! {text {{label}}}
            })
            .collect::<Vec<_>>();
        let action_row = (!actions.is_empty()).then(|| {
            let buttons=actions.into_iter().map(|(action,key)|AnyView::new(view! {
                Button(size=ButtonSize::Sm, disabled=Signal::derive_local(move ||self.busy.get()),
                    on:click=move |_|self.run(mail,action,Some(id))) {{text(key)}}
            })).collect::<Vec<_>>();
            view! {row(class="mail-queue-actions"){{buttons}}}
        });
        AnyView::new(view! {
            column(class="mail-queue-info"){
                text {{item.message_id}}
                text {{policy}}
                {(!notes.is_empty()).then(||view!{text {{notes}}})}
                {recipients}
                {action_row}
                {move||self.history.get().into_iter().map(|attempt|{
                    let details=history_line(attempt);
                    view!{text(class="mail-compose-hint"){{details}}}
                }).collect::<Vec<_>>()}
            }
        })
    }
}
fn history_line(attempt: Attempt) -> String {
    let mut parts = vec![
        format!("#{}", attempt.id),
        attempt.operation,
        attempt.result,
        attempt.detail,
    ];
    parts.extend(
        attempt
            .envelope
            .into_iter()
            .filter_map(|r| r.code.map(|code| format!("RCPT {} {code}", r.address))),
    );
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) fn describe(item: &Item) -> String {
    format!(
        "{} · {}",
        text(&format!("mail-queue-{}", item.delivery)),
        text(&format!("mail-archive-{}", item.archive))
    )
}
