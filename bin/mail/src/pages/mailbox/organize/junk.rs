use super::{Dialog, Mailbox, Organize, text};
use crate::features::transport::{
    Account,
    junk::{self, Status},
};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::DialogTitleProps,
    field::InputFieldProps,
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
        mail.run_blocking(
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
                let address = address.clone();
                button(
                    format!("{} · {address}", text("mail-junk-remove")),
                    move || {
                        let address = address.clone();
                        self.junk_change(mail, None, move |a| junk::trust(a, &address, false))
                    },
                )
            }
            Row::Originals => AnyView::new(view! {text{{text("mail-junk-held")}}}),
            Row::Held(entry) => {
                let name = entry.subject.clone();
                let source = entry.origin.clone();
                let id = entry.id;
                let kind = text(if entry.automatic {
                    "mail-junk-auto"
                } else {
                    "mail-junk-manual"
                });
                let until = chrono::DateTime::from_timestamp(entry.expires, 0)
                    .map(|utc| {
                        utc.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d")
                            .to_string()
                    })
                    .unwrap_or_default();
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
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle{{text("mail-junk-title")}}
            {button(text(if enabled{"mail-junk-enabled"}else{"mail-junk-disabled"}),move||self.junk_change(mail,None,move|a|junk::enable(a,!enabled)))}
            text{{gds::t_untracked!("mail-junk-counts",junk,good)}}
            text{{text("mail-junk-source")}}
            row(class="mail-org-controls"){
                InputField(label=text("mail-junk-address"),placeholder=text("mail-junk-address"),value=Binding::controlled(Signal::derive_local(move||address.get()),move|s|address.set(s))) {}
                {button(text("mail-junk-add"),move||{let v=address.get_untracked();self.junk_change(mail,None,move|a|junk::trust(a,&v,true))})}
            }
            {list}
        }})
    }
}
