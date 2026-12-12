use super::{Dialog, Mailbox, Organize, text};
use crate::features::transport::{
    Account,
    junk::{self, Status},
};
use gds::ui::{
    ToggleSwitchProps,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::DialogTitleProps,
    field::{FieldLabelProps, InputFieldProps},
    settings::{SettingActionsProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps},
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

fn button(label: String, click: impl Fn() + 'static) -> AnyView {
    AnyView::new(
        view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|click()){{label}}},
    )
}
enum Row {
    Allowed(String),
    Originals,
    Held(junk::Held),
}
impl Organize {
    fn junk_change(
        self,
        mail: Mailbox,
        confirmation: Option<String>,
        work: impl FnOnce(&Account) -> anyhow::Result<Status> + Send + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        let previous = self.dialog.get_untracked();
        let request = uuid::Uuid::new_v4();
        self.show(Dialog::JunkLoading(request));
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Update local junk filter",
            move || work(&account),
            move |r| {
                self.busy.set(false);
                if !self.dialog.with_untracked(
                    |d| matches!(d,Some(Dialog::JunkLoading(current)) if *current==request),
                ) {
                    return;
                }
                match r {
                    Ok(status) => {
                        self.show(Dialog::Junk(status));
                        if let Some(note) = confirmation {
                            self.notice.set(note);
                        }
                    }
                    Err(e) => {
                        self.dialog.set(previous);
                        self.error(mail, e);
                    }
                }
            },
        )
    }
    pub(super) fn open_junk(self, mail: Mailbox) {
        self.junk_change(mail, None, junk::status)
    }
    pub(super) fn junk_view(self, mail: Mailbox, status: Status) -> AnyView {
        let enabled = status.enabled;
        let junk = i64::from(status.junk);
        let good = i64::from(status.good);
        let address = RwSignal::new_local(String::new());
        let rows = status
            .allow
            .into_iter()
            .map(Row::Allowed)
            .chain([Row::Originals])
            .chain(status.held.into_iter().map(Row::Held))
            .collect();
        let list = super::dialogs::paged(rows, move |row| match row {
            Row::Allowed(address) => {
                let address_display = address.clone();
                let address_rm = address.clone();
                AnyView::new(view! {
                    SettingRow {
                        SettingLabel {
                            FieldLabel {{address_display}}
                        }
                        SettingActions {
                            Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost, on:click=move |_| {
                                let address = address_rm.clone();
                                self.junk_change(mail, None, move |a| junk::trust(a, &address, false))
                            }) {{text("mail-junk-remove")}}
                        }
                    }
                })
            }
            Row::Originals => {
                AnyView::new(view! {text(class="gds-setting-group"){{text("mail-junk-held")}}})
            }
            Row::Held(entry) => {
                let name = entry.subject.clone();
                let source = entry.origin.clone();
                let id = entry.id;
                let kind = text(if entry.automatic {
                    "mail-junk-auto"
                } else {
                    "mail-junk-manual"
                });
                let until = mail.ui.display.epoch(entry.expires);
                let info = gds::t_untracked!("mail-junk-detail", kind, source, until);
                let recover = entry.saved.then(|| {
                    button(text("mail-junk-recover"), move || {
                        let local_folder = text("mail-junk-local-folder");
                        self.junk_change(mail, Some(text("mail-junk-recovered")), move |account| {
                            junk::recover(account, id, &local_folder)?;
                            junk::status(account)
                        });
                    })
                });
                AnyView::new(
                    view! {column(class="mail-org-dialog-content"){text{{name}} text{{info}} {recover}}},
                )
            }
        });
        let enabled_label = NodeRef::new();
        let enabled_binding =
            Binding::controlled(Signal::stored_local(enabled), move |next: bool| {
                self.junk_change(mail, None, move |a| junk::enable(a, next))
            });
        let embedded = self.embedded.get_untracked();
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            {(!embedded).then(|| view!{DialogTitle{{text("mail-junk-title")}}}.into_view())}
            SettingRow {
                SettingLabel {
                    FieldLabel(node_ref=enabled_label) {{text(if enabled{"mail-junk-enabled"}else{"mail-junk-disabled"})}}
                    SettingDescription {{gds::t_untracked!("mail-junk-counts", junk, good)}}
                }
                SettingActions {
                    ToggleSwitch(checked=enabled_binding, disabled=Signal::derive_local(move || self.busy.get()), labelled_by=Some(enabled_label))
                }
            }
            SettingDescription{{text("mail-junk-source")}}
            row(class="mail-org-controls"){
                InputField(compact=true, label=text("mail-junk-address"),placeholder=text("mail-junk-address"),value=Binding::controlled(Signal::derive_local(move||address.get()),move|s|address.set(s))) {}
                Button(
                    size=ButtonSize::Sm,
                    variant=ButtonVariant::Outline,
                    disabled=Signal::derive_local(move || self.busy.get() || address.with(|s| s.trim().is_empty())),
                    on:click=move |_| {
                        let v = address.get_untracked();
                        if !v.trim().is_empty() {
                            address.set(String::new());
                            self.junk_change(mail, None, move |a| junk::trust(a, &v, true));
                        }
                    }
                ) {{text("mail-junk-add")}}
            }
            {list}
        }})
    }
}
