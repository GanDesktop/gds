//! Server subscriptions and folder-scoped offline storage controls.
use super::{Mailbox, text, transport};
use crate::entities::inbox::Folder;
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{
        ConfirmDialogProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogSize,
        DialogTitleProps, ModalDialogProps,
    },
    settings::{SettingActionsProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps},
};
use zgui::{prelude::*, reactive::UnsyncCallback};
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
pub(super) struct FolderTools {
    open: RwSignal<bool, LocalStorage>,
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
    evict: RwSignal<Option<String>, LocalStorage>,
}

impl FolderTools {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            busy: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            evict: RwSignal::new_local(None),
        }
    }

    pub(super) fn show(self) {
        self.notice.set(String::new());
        self.open.set(true);
    }

    pub(super) fn confirm_eviction(self, folder: String) {
        self.evict.set(Some(folder));
    }

    fn change(self, mail: Mailbox, folder: String, subscribed: bool) {
        if self.busy.get_untracked() || mail.offline.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set(String::new());
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Change IMAP subscription",
            move || transport::set_subscription(&account, &folder, subscribed),
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(folders) => mail.folder.available.set(folders),
                    Err(error) => self
                        .notice
                        .set(format!("{} · {error:#}", text("mail-subscription-error"))),
                }
            },
        );
    }

    fn row(self, mail: Mailbox, folder: Folder) -> AnyView {
        let state = text(match folder.subscribed {
            Some(true) => "mail-subscribed",
            Some(false) => "mail-unsubscribed",
            None => "mail-subscription-unknown",
        });
        let desired = folder.subscribed != Some(true);
        let action = text(if desired {
            "mail-subscribe"
        } else {
            "mail-unsubscribe"
        });
        let name = folder.name;
        let target = name.clone();
        AnyView::new(view! {
            SettingRow {
                SettingLabel {
                    text {{name}}
                    SettingDescription {{state}}
                }
                SettingActions { Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline,
                    disabled = Signal::derive_local(move || self.busy.get() || mail.offline.get()),
                    on:click = move |_| self.change(mail,target.clone(),desired)) {{action}} }
            }
        })
    }

    fn clear(self, mail: Mailbox, folder: String) {
        let target = folder.clone();
        let position = mail.current_position();
        let order = mail.listing.order.get_untracked();
        let request = mail.folder.request.get_untracked();
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Remove downloaded bodies",
            move || {
                let count = transport::clear_bodies(&account, &target)?;
                Ok((
                    count,
                    transport::ordered_page(&account, &target, order, position)?,
                ))
            },
            move |result| match result {
                Err(error) => mail
                    .status
                    .set(format!("{} · {error:#}", text("mail-evict-error"))),
                Ok((count, page)) => {
                    mail.folder.sync_revision.update(|v| *v += 1);
                    if mail.folder.active.get_untracked() == folder
                        && mail.folder.request.get_untracked() == request
                    {
                        if let Some((page, range)) = page {
                            mail.apply_page(page, range, true);
                        }
                        mail.status.set(gds::t_untracked!(
                            "mail-evict-complete",
                            count = count as i64
                        ));
                    }
                }
            },
        );
    }

    pub(super) fn view(self, mail: Mailbox) -> AnyView {
        let confirmation = Binding::controlled(
            Signal::derive_local(move || self.evict.with(Option::is_some)),
            |_| {},
        );
        AnyView::new(view! {
            column {
                ModalDialog(open = self.open, size = DialogSize::Md) {
                    column(class="mail-folder-dialog") {
                        DialogHeader { DialogTitle {{text("mail-subscriptions")}} }
                        {move ||mail.offline.get().then(||view!{text(class="mail-list-excerpt") {{text("mail-subscription-offline")}}})}
                        scroll(class="mail-folder-scroll") {
                            column {
                                {move || mail.folder.available.get().into_iter().map(|folder|self.row(mail,folder)).collect::<Vec<_>>()}
                            }
                        }
                        {move || (!self.notice.get().is_empty()).then(||view!{text(a11y:role=zgui::vocab::Role::Status) {{move ||self.notice.get()}}})}
                        DialogFooter { Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.open.set(false)) {{text("mail-folder-done")}} }
                    }
                }
                ConfirmDialog(open=confirmation,title=text("mail-evict-title"),
                    description=Signal::derive_local(move || gds::t_untracked!("mail-evict-description", folder=self.evict.get().unwrap_or_default())),
                    confirm_label=text("mail-evict-confirm"),cancel_label=text("mail-file-cancel"), destructive=true,
                    on_decision=UnsyncCallback::new(move |decision:DialogDecision|{
                        if let Some(folder)=self.evict.try_update(Option::take).flatten() && decision.is_confirmed(){self.clear(mail,folder);}
                    }))
            }
        })
    }
}
