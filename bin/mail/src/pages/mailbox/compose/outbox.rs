use super::*;
use crate::entities::outbox::{Attempt, Item};
use crate::widgets::collection::{self, MailListProps};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    page::{
        ContentPageProps, PageActionsProps, PageHeaderProps, PageTableAreaProps, PageTitleProps,
    },
};

#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct QueueView {
    pub open: RwSignal<bool>,
    rows: RwSignal<Vec<Item>, LocalStorage>,
    selected: RwSignal<Option<Uuid>>,
    history: RwSignal<Vec<Attempt>, LocalStorage>,
    busy: RwSignal<bool>,
    pub(super) wake: RwSignal<i64>,
    pending: RwSignal<Vec<(Action, Option<Uuid>)>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    List,
    Flush,
    Review,
    Submit,
    SubmitGmail,
    Now,
    Cancel,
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
            wake: RwSignal::new(0),
            pending: RwSignal::new(Vec::new()),
        }
    }
    pub(in crate::pages::mailbox) fn show(self, mail: Mailbox) {
        self.show_item(mail, None);
    }
    pub(super) fn show_item(self, mail: Mailbox, id: Option<Uuid>) {
        mail.draft.restore();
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
    pub(super) fn refresh(self, mail: Mailbox) {
        self.run(mail, Action::List, None);
    }
    pub(super) fn accepted_sources(self) -> Vec<String> {
        self.rows.with_untracked(|rows| {
            rows.iter()
                .filter(|r| !r.restore_review && r.delivery == "accepted")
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
        if mail.offline.get_untracked()
            && !matches!(action, Action::List | Action::Cancel | Action::Review)
        {
            mail.status.set(text("mail-schedule-offline"));
            return;
        }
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
        let resume = if action == Action::Cancel {
            self.rows.with_untracked(|rows| {
                rows.iter()
                    .find(|r| Some(r.id) == id)
                    .and_then(|r| r.source.as_deref())
                    .and_then(|s| s.split_once(':'))
                    .and_then(|(id, _)| Uuid::parse_str(id).ok())
            })
        } else {
            None
        };
        let drafts = mail.draft.local.store.get_untracked();
        mail.tasks.run_blocking(
            "Update mail outbox",
            move || {
                match (action, id) {
                    (Action::Flush, _) => {
                        transport::flush_outbox(&account)?;
                    }
                    (Action::Review, Some(id)) => {
                        transport::review_restored(&account, id)?;
                    }
                    (Action::Now, Some(id)) => {
                        transport::send_scheduled_now(&account, id)?;
                    }
                    (Action::Cancel, Some(id)) => {
                        transport::cancel_scheduled(&account, id)?;
                    }
                    (Action::Submit, Some(id)) => {
                        transport::submit_queued(&account, id)?;
                    }
                    (Action::SubmitGmail, Some(id)) => {
                        transport::submit_via_gmail(&account, id)?;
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
                    .any(|r| !r.restore_review && r.delivery == "accepted" && r.source.is_some())
                {
                    let drafts = match drafts {
                        Some(drafts) => drafts,
                        None => Arc::new(Store::for_sender(&data_dir()?, &account)?.0),
                    };
                    for source in rows
                        .iter()
                        .filter(|r| !r.restore_review && r.delivery == "accepted")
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
                            if self.open.get_untracked()
                                && let Some(draft) = resume
                                && let Some(entry) =
                                    mail.draft.local.entries.with_untracked(|items| {
                                        items.iter().find(|e| e.id == draft).cloned()
                                    })
                            {
                                mail.draft.activate(entry.id, entry.fields);
                                mail.status.set(text("mail-schedule-restored"));
                            }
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
        AnyView::new(view! {
            ContentPage(class = "mail-compose-page") {
                PageHeader {
                    PageTitle {{text("mail-outbox")}}
                    PageActions {
                        Button(icon = gds::ui::IconName::RefreshCw, size = ButtonSize::Sm,
                            disabled = Signal::derive_local(move || self.busy.get() || mail.offline.get()),
                            on:click = move |_| self.run(mail, Action::Flush, None)) {{text("mail-outbox-process")}}
                    }
                }
                PageTableArea {
                    MailList {
                        {move || self.rows.with(Vec::is_empty)
                            .then(|| collection::empty(gds::ui::IconName::Send, text("mail-outbox-empty"), None))}
                        {move || {
                            let selected = self.selected.get();
                            self.rows.get().into_iter().map(|item| self.entry(mail, item, selected)).collect::<Vec<_>>()
                        }}
                    }
                }
            }
        })
    }

    fn entry(self, mail: Mailbox, item: Item, selected: Option<Uuid>) -> AnyView {
        let id = item.id;
        let title = if item.subject.is_empty() {
            text("mail-no-subject")
        } else {
            item.subject.clone()
        };
        let status = describe(&item);
        let accessible_name = format!("{title} · {status}");
        AnyView::new(view! {
            column(class = "mail-queue-entry") {
                Button(variant = ButtonVariant::Ghost, class = "mail-compose-draft-row", a11y:label = accessible_name, on:click = move |_| {
                    self.selected.set(Some(id));
                    self.history.set(Vec::new());
                    self.run(mail, Action::List, Some(id));
                }) {
                    column(class = "mail-compose-draft-summary") {
                        text {{title}}
                        text(class = "mail-compose-hint") {{status}}
                    }
                }
                {(selected == Some(id)).then(|| self.details(mail, item))}
            }
        })
    }

    fn details(self, mail: Mailbox, item: Item) -> AnyView {
        let mut actions = Vec::new();
        let timing = item.schedule.as_ref().map(|p| {
            if p.wall.ends_with(&p.zone) {
                p.wall.clone()
            } else {
                format!("{} · {}", p.wall, p.zone)
            }
        });
        let release = item
            .schedule
            .as_ref()
            .and_then(|p| Some((p, chrono::DateTime::from_timestamp(p.released?, 0)?)))
            .map(|(p, at)| {
                let stamp = mail.ui.display.precise(at.into());
                match p.release_reason.as_deref() {
                    Some("manual") => gds::t_untracked!("mail-schedule-released-now", time = stamp),
                    _ if at.timestamp().saturating_sub(p.due) > 59 => {
                        gds::t_untracked!("mail-schedule-released-late", time = stamp)
                    }
                    _ => gds::t_untracked!("mail-schedule-released", time = stamp),
                }
            });
        let held = item.held();
        if held {
            actions.push((Action::Cancel, "mail-schedule-cancel"));
            if !mail.offline.get_untracked() {
                actions.push((Action::Now, "mail-send-now"));
            }
        }
        let gmail = item.can_submit_via_gmail()
            && mail
                .account
                .with_value(|account| account.supports_gmail_submission());
        if !mail.offline.get_untracked() {
            if item.delivery == "queued" && !item.gmail_submission {
                let label = if gmail {
                    "mail-outbox-submit-smtp"
                } else {
                    "mail-outbox-submit"
                };
                actions.push((Action::Submit, label));
            }
            if gmail {
                actions.push((Action::SubmitGmail, "mail-outbox-submit-gmail"));
            }
        }
        if !item.gmail_submission
            && matches!(item.delivery.as_str(), "rejected" | "partial" | "deferred")
        {
            actions.push((Action::Retry, "mail-outbox-retry"));
        }
        if item.archive == "pending" {
            actions.push((Action::Archive, "mail-outbox-archive"));
        }
        if item.delivery == "unknown" || item.archive == "unknown" {
            actions.push((Action::Check, "mail-outbox-check"));
        }
        if item.restore_review {
            actions.clear();
            actions.push((Action::Review, "mail-backup-review"));
        }
        let restore_review = item.restore_review;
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
                Button(size=ButtonSize::Sm, disabled=Signal::derive_local(move ||self.busy.get()||(mail.offline.get() && !matches!(action, Action::Cancel | Action::Review))),
                    on:click=move |_|self.run(mail,action,Some(id))) {{text(key)}}
            })).collect::<Vec<_>>();
            view! {row(class="mail-queue-actions"){{buttons}}}
        });
        AnyView::new(view! {
            column(class="mail-queue-info"){
                {restore_review.then(||view!{text(class="mail-status"){{text("mail-backup-review-hint")}}})}
                {timing.map(|value|view!{text {{value}}})}
                {release.map(|value|view!{text(class="mail-status") {{value}}})}
                {held.then(||view!{text(class="mail-status") {{text("mail-schedule-policy")}}})}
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
    let gmail = attempt.operation == "gmail_api";
    let receipt = attempt.gmail_id.filter(|id| !attempt.detail.contains(id));
    let mut parts = vec![
        format!("#{}", attempt.id),
        if gmail {
            "Gmail API".to_string()
        } else {
            attempt.operation
        },
        attempt.result,
        attempt.detail,
    ];
    if let Some(id) = receipt {
        parts.push(format!("Gmail ID {id}"));
    }
    if !gmail {
        parts.extend(
            attempt
                .envelope
                .into_iter()
                .filter_map(|r| r.code.map(|code| format!("RCPT {} {code}", r.address))),
        );
    }
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) fn describe(item: &Item) -> String {
    if item.restore_review {
        return format!(
            "{} · {}",
            text("mail-backup-paused"),
            text(&format!("mail-queue-{}", item.delivery))
        );
    }
    if item.held() || item.delivery == "cancelled" {
        return text(&format!("mail-queue-{}", item.delivery));
    }
    format!(
        "{} · {}",
        text(&format!("mail-queue-{}", item.delivery)),
        text(&format!("mail-archive-{}", item.archive))
    )
}
