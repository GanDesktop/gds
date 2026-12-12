//! Present the shared folder tasks under the current window owner.
use super::{Mailbox, text};
use crate::features::{
    search,
    transport::monitor::{Hub, Phase, Preferences, Snapshot},
};
use anyhow::Result;
use gds::ui::{
    FooterStatusPopoverProps, FooterStatusTone, IconName, SegmentedControlProps, SegmentedOption,
    SegmentedSize, ToggleSwitchProps, ToggleSwitchSize,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    notifications::{Level, Report},
};
use zgui::{
    prelude::*,
    reactive::{StoredValue, UnsyncCallback},
};
use zgui_ui_primitives::Binding;

use std::{collections::HashMap, sync::Arc};
pub(super) type Shared = StoredValue<Arc<Hub>, LocalStorage>;
#[derive(Clone, Copy)]
pub(super) struct Panel {
    hub: Shared,
    rows: RwSignal<Vec<Snapshot>, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
    notice: RwSignal<String>,
}
impl Panel {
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
        mail.tasks.run_blocking(
            "Update monitored accounts",
            move || hub.reconcile(&search::sources()?, online),
            move |r| {
                if let Err(e) = r {
                    self.notice.set(e.to_string());
                }
            },
        );
    }
    pub(super) fn start(self, mail: Mailbox, window_alerts: bool) {
        let hub = self.hub.get_value();
        hub.listen();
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
                let active = mail.folder.active.get_untracked();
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
                        if window_alerts
                            && row.arrivals > arrivals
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
                        mail.folder.sync_revision.update(|v| *v += 1);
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
                        mail.folder.fetching.set(false);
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
        let folder = mail.folder.active.get_untracked();
        mail.folder.begin_request();
        mail.status.set(text("mail-receiving"));
        let result = self
            .hub
            .with_value(|h| mail.account.with_value(|a| h.request(a, &folder, before)));
        if let Err(e) = result {
            mail.folder.fetching.set(false);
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
                gds::t_untracked!("mail-sync-next", time = mail.ui.display.epoch(t as i64))
            ));
        }
        let success = row
            .last_success
            .map(|t| gds::t_untracked!("mail-sync-last", time = mail.ui.display.epoch(t)))
            .unwrap_or_else(|| text("mail-sync-never"));
        let error = (!row.detail.is_empty())
            .then(|| AnyView::new(view! {text(class="mail-org-help"){{row.detail}}}));
        let push=(row.folder=="INBOX").then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{
            let hub=self.hub.get_value();let key=push_key.clone();
            mail.tasks.run_blocking("Configure automatic mail checks",move||hub.configure(&key,Preferences{push:!settings.push,..settings}),move|r|self.outcome(r));
        }){{text(if settings.push{"mail-sync-use-poll"}else{"mail-sync-use-idle"})}}}));
        AnyView::new(view! {column(class="mail-org-log-entry"){
            text(class="mail-list-subject"){{title}}
            text(a11y:role=zgui::vocab::Role::Status){{detail}}
            text(class="mail-org-help"){{success}}
            {error}
            row(class="mail-org-controls"){
                Button(
                    size=ButtonSize::Sm,
                    variant=ButtonVariant::Outline,
                    disabled=!matches!(row.phase, Phase::Syncing | Phase::Queued | Phase::Negotiating),
                    on:click=move |_|self.outcome(self.hub.with_value(|h|h.cancel(&key,&folder))),
                ){{text("mail-sync-cancel")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{if mail.account.with_value(|a|a.incoming_key().is_ok_and(|key|key==retry_key)){mail.offline.set(false);}self.outcome(self.hub.with_value(|h|h.retry(&retry_key,&retry_folder)));}){{text("mail-sync-retry")}}
                {push}
            }
        }})
    }
    pub(super) fn footer_popover(self, mail: Mailbox) -> AnyView {
        let tab = RwSignal::new_local(String::from("activity"));
        let tone = Signal::derive_local(move || {
            if mail.offline.get() {
                return FooterStatusTone::Offline;
            }
            let rows = self.rows.get();
            let syncing = mail.files.has_active()
                || mail.folder.fetching.get()
                || rows.iter().any(|r| {
                    matches!(r.phase, Phase::Syncing | Phase::Queued | Phase::Negotiating)
                });
            let issues = rows
                .iter()
                .filter(|r| matches!(r.phase, Phase::Failed | Phase::Authentication))
                .count()
                + mail.organize.attention_count();
            if issues > 0 {
                FooterStatusTone::Attention
            } else if syncing {
                FooterStatusTone::Active
            } else {
                FooterStatusTone::Idle
            }
        });
        let badge = Signal::derive_local(move || {
            let issues = self.rows.with(|rows| {
                rows.iter()
                    .filter(|r| matches!(r.phase, Phase::Failed | Phase::Authentication))
                    .count()
            }) + mail.organize.attention_count();
            (issues > 0).then(|| issues.to_string())
        });
        let trigger_label = Signal::derive_local(move || match tone.get() {
            FooterStatusTone::Offline => text("mail-footer-offline"),
            FooterStatusTone::Active => text("mail-footer-syncing"),
            FooterStatusTone::Attention => text("mail-footer-attention"),
            FooterStatusTone::Idle => text("mail-footer-synced"),
        });
        let offline_binding = Binding::controlled(
            Signal::derive_local(move || mail.offline.get()),
            move |next: bool| {
                mail.offline.set(next);
                self.accounts(mail);
                if next {
                    mail.draft.queue.restore_offline(mail);
                } else {
                    mail.draft.queue.reconnect(mail);
                    mail.receive();
                }
            },
        );
        let tabs = Signal::derive_local(move || {
            let mut queue_opt = SegmentedOption::new("queue", text("mail-footer-tab-queue"));
            let attn = mail.organize.attention_count();
            if attn > 0 {
                queue_opt = queue_opt.badge(attn.to_string());
            }
            vec![
                SegmentedOption::new("activity", text("mail-footer-tab-activity")),
                queue_opt,
            ]
        });
        let open = Binding::controlled(
            Signal::derive_local(move || self.open.get()),
            move |next: bool| {
                self.open.set(next);
                if next {
                    mail.organize.refresh(mail);
                }
            },
        );
        AnyView::new(view! {
            FooterStatusPopover(
                open = open,
                tone = tone,
                label = trigger_label,
                tooltip = Signal::stored_local(text("mail-sync-tasks")),
                badge = badge,
            ) {
                column(class = "mail-status-popover-body") {
                    row(class = "mail-status-popover-top") {
                        row(class = "mail-status-popover-offline") {
                            text(class = "mail-status-popover-label") {{text("mail-footer-offline-toggle")}}
                            ToggleSwitch(
                                checked = offline_binding,
                                size = ToggleSwitchSize::Sm,
                                label = text("mail-footer-offline-toggle"),
                            )
                        }
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Outline,
                            icon = IconName::RefreshCw,
                            loading = Signal::derive_local(move || mail.folder.fetching.get()),
                            disabled = Signal::derive_local(move || mail.offline.get()),
                            on:click = move |_| mail.receive(),
                        ) {{text("mail-receive")}}
                    }
                    box(class = "mail-status-popover-tabs") {
                        SegmentedControl(
                            options = tabs,
                            value = Signal::derive_local(move || tab.get()),
                            on_change = UnsyncCallback::new(move |next| tab.set(next)),
                            size = SegmentedSize::Sm,
                            label = text("mail-sync-tasks"),
                        )
                    }
                    scroll(class = "mail-status-popover-scroll") {
                        {move || if tab.get() == "activity" {
                            AnyView::new(view! {
                                column(class = "mail-status-popover-list") {
                                    {mail.files.transfer_entry()}
                                    {move || {
                                        let rows = self.rows.get();
                                        if rows.is_empty() && !mail.files.has_active() {
                                            vec![AnyView::new(view! {
                                                text(class = "mail-status-popover-empty") {{text("mail-footer-no-activity")}}
                                            })]
                                        } else {
                                            rows.into_iter().map(|r| self.row(mail, r)).collect::<Vec<_>>()
                                        }
                                    }}
                                    {move || (!self.notice.get().is_empty()).then(|| view! {
                                        text(class = "mail-org-help", a11y:role = Role::Alert) {{move || self.notice.get()}}
                                    }.into_view())}
                                }
                            })
                        } else {
                            AnyView::new(view! {
                                column(class = "mail-status-popover-list") {
                                    row(class = "mail-status-popover-quick-row") {
                                        Button(
                                            size = ButtonSize::Sm,
                                            variant = ButtonVariant::Outline,
                                            icon = IconName::Send,
                                            on:click = move |_| {
                                                self.open.set(false);
                                                mail.close_subpage();
                                                mail.draft.queue.show(mail);
                                            },
                                        ) {{text("mail-footer-outbox-link")}}
                                        Button(
                                            size = ButtonSize::Sm,
                                            variant = ButtonVariant::Ghost,
                                            on:click = move |_| {
                                                self.open.set(false);
                                                mail.organize.open_history(mail);
                                            },
                                        ) {{text("mail-footer-history-link")}}
                                    }
                                    {mail.organize.popover_queue_summary(mail)}
                                }
                            })
                        }}
                    }
                    row(class = "mail-status-popover-footer") {
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Ghost,
                            on:click = move |_| {
                                self.open.set(false);
                                mail.workspace.show_storage_diagnostics(mail);
                            },
                        ) {{text("mail-footer-diagnostics")}}
                    }
                }
            }
        })
    }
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
