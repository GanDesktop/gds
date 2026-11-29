//! Account and folder preferences share the same persisted rules as the CLI.
use super::{Mailbox, text};
use crate::{
    entities::inbox::download::Policy,
    features::transport::download::{self, Status},
};
use anyhow::{Context, Result, ensure};
use gds::ui::{
    ToggleSwitchProps,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::{FieldLabelProps, InputFieldProps},
};
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Downloads {
    open: RwSignal<bool, LocalStorage>,
    folder: RwSignal<String, LocalStorage>,
    account_scope: RwSignal<bool>,
    busy: RwSignal<bool>,
    days: RwSignal<String, LocalStorage>,
    body: RwSignal<String, LocalStorage>,
    attachment: RwSignal<String, LocalStorage>,
    pin: RwSignal<bool, LocalStorage>,
    prefetch: RwSignal<bool, LocalStorage>,
    inherited: RwSignal<bool>,
    notice: RwSignal<String>,
    usage: RwSignal<String>,
}

fn size(value: Option<i64>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    for (unit, scale) in [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if value > 0 && value % scale == 0 {
            return format!("{} {unit}", value / scale);
        }
    }
    format!("{value} B")
}

fn bytes(input: String) -> Result<Option<i64>> {
    let value = input.trim().to_ascii_lowercase();
    if value.is_empty() {
        return Ok(None);
    }
    let (number, scale) = [
        ("gib", 1 << 30),
        ("mib", 1 << 20),
        ("kib", 1 << 10),
        ("b", 1),
    ]
    .into_iter()
    .find_map(|(unit, scale)| value.strip_suffix(unit).map(|n| (n, scale)))
    .unwrap_or((&value, 1));
    let amount = number
        .trim()
        .parse::<i64>()
        .ok()
        .and_then(|v| v.checked_mul(scale))
        .context(text("mail-download-invalid"))?;
    ensure!(amount >= 0, "{}", text("mail-download-invalid"));
    Ok(Some(amount))
}

impl Downloads {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            folder: RwSignal::new_local(String::new()),
            account_scope: RwSignal::new(false),
            busy: RwSignal::new(false),
            days: RwSignal::new_local(String::new()),
            body: RwSignal::new_local(String::new()),
            attachment: RwSignal::new_local(String::new()),
            pin: RwSignal::new_local(false),
            prefetch: RwSignal::new_local(true),
            inherited: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            usage: RwSignal::new(String::new()),
        }
    }

    pub(super) fn show(self, mail: Mailbox) {
        self.folder.set(mail.active_folder.get_untracked());
        self.open.set(true);
        self.load(mail, false);
    }

    fn scope(self) -> String {
        if self.account_scope.get_untracked() {
            String::new()
        } else {
            self.folder.get_untracked()
        }
    }
    fn load(self, mail: Mailbox, global: bool) {
        self.busy.set(true);
        self.notice.set(String::new());
        self.account_scope.set(global);
        let folder = self.scope();
        let account = mail.account.get_value();
        mail.run_blocking(
            "Read download preferences",
            move || download::status(&account, &folder),
            move |r| self.apply(r),
        );
    }

    fn apply(self, result: Result<Status>) {
        self.busy.set(false);
        match result {
            Ok(status) => {
                let p = status.settings.effective;
                self.days
                    .set(p.days.map(|v| v.to_string()).unwrap_or_default());
                self.body.set(size(p.body_budget));
                self.attachment.set(size(p.attachment_budget));
                self.pin.set(p.pin);
                self.prefetch.set(p.prefetch);
                self.inherited
                    .set(!self.account_scope.get_untracked() && !status.settings.overridden);
                self.usage.set(gds::t_untracked!(
                    "mail-download-usage",
                    count = status.usage.messages as i64,
                    body = size(Some(status.usage.body)),
                    files = size(Some(status.usage.attachment))
                ));
            }
            Err(e) => self.notice.set(format!("{e:#}")),
        }
    }

    fn save(self, mail: Mailbox, inherit: bool) {
        let scope = self.scope();
        let rule = if inherit {
            None
        } else {
            let read = || -> Result<Policy> {
                let days = self.days.get_untracked();
                let days = if days.trim().is_empty() {
                    None
                } else {
                    Some(days.trim().parse().context(text("mail-download-invalid"))?)
                };
                Ok(Policy {
                    days,
                    prefetch: self.prefetch.get_untracked(),
                    body_budget: bytes(self.body.get_untracked())?,
                    attachment_budget: bytes(self.attachment.get_untracked())?,
                    pin: !scope.is_empty() && self.pin.get_untracked(),
                })
            };
            match read() {
                Ok(p) => Some(p),
                Err(e) => {
                    self.notice.set(format!("{e:#}"));
                    return;
                }
            }
        };
        self.busy.set(true);
        self.notice.set(String::new());
        let folder = self.folder.get_untracked();
        let online = !mail.offline.get_untracked();
        let account = mail.account.get_value();
        mail.run_blocking(
            "Save offline mail preferences",
            move || {
                download::set(&account, &scope, rule.as_ref())?;
                let sync = online.then(|| download::synchronize(&account, &folder));
                Ok((download::status(&account, &scope)?, sync))
            },
            move |result| match result {
                Ok((status, sync)) => {
                    self.apply(Ok(status));
                    self.notice.set(match sync {
                        None => text("mail-download-saved"),
                        Some(Err(e)) => format!("{} · {e:#}", text("mail-download-saved")),
                        Some(Ok(r)) => gds::t_untracked!(
                            "mail-download-result",
                            fetched = r.downloaded as i64,
                            large = r.too_large as i64,
                            cleared = r.removed as i64,
                            retained = r.retained_unverified as i64
                        ),
                    });
                    mail.sync_revision.update(|v| *v += 1);
                    mail.load_cached(mail.history.get_untracked(), false);
                }
                Err(e) => self.apply(Err(e)),
            },
        );
    }

    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        let pin_label = NodeRef::new();
        let prefetch_label = NodeRef::new();
        let busy = Signal::derive_local(move || self.busy.get());
        let field = move |key: &'static str,
                          hint: &'static str,
                          value: RwSignal<String, LocalStorage>| {
            let label = NodeRef::new();
            let input = NodeRef::new();
            AnyView::new(view! {column {
                FieldLabel(node_ref=label,on:click=move |_|input.focus()) {{text(key)}}
                InputField(node_ref=input,labelled_by=label,placeholder=text(hint),value=value,disabled=busy)
            }})
        };
        AnyView::new(view! {
            ModalDialog(open=self.open,size=DialogSize::Md){
                column(class="mail-folder-dialog"){
                    DialogTitle {{text("mail-download-title")}}
                    row(class="mail-org-controls"){
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||self.account_scope.get()),on:click=move |_|self.load(mail,true)){{text("mail-download-account")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||!self.account_scope.get()),on:click=move |_|self.load(mail,false)){{move||self.folder.get()}}
                    }
                    scroll(class="mail-folder-scroll"){
                        column(class="mail-org-dialog-content"){
                            {move||self.inherited.get().then(||view!{text(class="mail-org-help"){{text("mail-download-inherited")}}})}
                            row(class="mail-org-controls"){
                                ToggleSwitch(checked=self.prefetch,disabled=busy,labelled_by=Some(prefetch_label))
                                text(node_ref=prefetch_label){{text("mail-download-prefetch")}}
                            }
                            {move||(!self.account_scope.get()).then(||AnyView::new(view!{
                                row(class="mail-org-controls"){
                                    ToggleSwitch(checked=self.pin,disabled=busy,labelled_by=Some(pin_label))
                                    text(node_ref=pin_label){{text("mail-download-pin")}}
                                }
                            }))}
                            {field("mail-download-days","mail-download-days-hint",self.days)}
                            {field("mail-download-body-budget","mail-download-size-hint",self.body)}
                            {field("mail-download-files","mail-download-size-hint",self.attachment)}
                            text(class="mail-org-help"){{text("mail-download-description")}}
                            text(class="mail-org-help"){{move||self.usage.get()}}
                        }
                    }
                    {move||(!self.notice.get().is_empty()).then(||view!{text(a11y:role=zgui::vocab::Role::Status){{move||self.notice.get()}}})}
                    row(class="mail-org-controls"){
                        Button(size=ButtonSize::Sm,disabled=busy,on:click=move |_|self.save(mail,false)){{text("mail-org-save")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.save(mail,true)){{text("mail-download-reset")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.open.set(false)){{text("mail-folder-done")}}
                    }
                }
            }
        })
    }
}
