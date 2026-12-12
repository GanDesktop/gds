use super::*;
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{ConfirmDialogProps, DialogDecision, DialogSize, DialogTitleProps, ModalDialogProps},
    field::InputFieldProps,
    spinner::SpinnerProps,
};
use zgui::reactive::UnsyncCallback;
use zgui_ui_primitives::Binding;

fn role_name(role: Role) -> String {
    text(match role {
        Role::Drafts => "mail-drafts",
        Role::Sent => "mail-account-sent-role",
        Role::Archive => "mail-org-role-archive",
        Role::Junk => "mail-org-role-junk",
        Role::Trash => "mail-org-role-trash",
    })
}
pub(super) fn paged<T: 'static>(items: Vec<T>, draw: impl Fn(&T) -> AnyView + 'static) -> AnyView {
    const PAGE: usize = 25;
    let count = items.len();
    let items = StoredValue::new_local(items);
    let offset = RwSignal::new_local(0usize);
    AnyView::new(view! {column(class="mail-org-dialog-content"){
        scroll(class="mail-folder-scroll"){column(class="mail-org-dialog-content"){
            {move||items.with_value(|v|v.iter().skip(offset.get()).take(PAGE).map(&draw).collect::<Vec<_>>())}
        }}
        {(count>PAGE).then(||view!{row(class="mail-org-controls"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||offset.get()==0),on:click=move |_|offset.update(|n|*n=n.saturating_sub(PAGE))){{text("mail-rules-prev")}}
            text(class="mail-tabular"){{move||format!("{}–{} / {}",offset.get()+1,(offset.get()+PAGE).min(count),count)}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||offset.get()+PAGE>=count),on:click=move |_|offset.update(|n|*n+=PAGE)){{text("mail-rules-next")}}
        }})}
    }})
}
impl Organize {
    pub(in crate::pages::mailbox) fn embedded_rules(
        self,
        mail: Mailbox,
        kind: crate::pages::mailbox::workspace::RulesTab,
    ) -> AnyView {
        use crate::pages::mailbox::workspace::RulesTab;
        self.embedded.set(true);
        match kind {
            RulesTab::Local => self.open_rules(mail),
            RulesTab::Sieve => self.open_sieve(mail),
            RulesTab::Junk => self.open_junk(mail),
        }
        zgui::reactive::on_cleanup_local(move || {
            let _ = self.embedded.try_set(false);
            let _ = self.dialog.try_update(|d| {
                if matches!(
                    d,
                    Some(
                        Dialog::Rules(_)
                            | Dialog::Sieve(_)
                            | Dialog::Junk(_)
                            | Dialog::JunkLoading(_)
                    )
                ) {
                    *d = None;
                }
            });
        });
        AnyView::new(view! {
            column(class = "mail-settings-embedded") {
                {move || self.dialog.get().map(|dialog| match dialog {
                    Dialog::Sieve(panel) => self.sieve_view(mail, panel),
                    Dialog::Rules(panel) => self.rule_view(mail, panel),
                    Dialog::Junk(status) => self.junk_view(mail, status),
                    Dialog::JunkLoading(_) => AnyView::new(view! {
                        row(class="mail-org-controls") {
                            Spinner(size = 14.0)
                            text(class="mail-org-help"){{text("mail-rules-loading")}}
                        }
                    }),
                    _ => AnyView::new(()),
                })}
                {move || (!self.notice.get().is_empty()).then(|| view! {
                    text(class = "gds-setting-description", a11y:role = zgui::vocab::Role::Status) {{move || self.notice.get()}}
                })}
            }
        })
    }

    pub(in crate::pages::mailbox) fn dialogs(self, mail: Mailbox) -> AnyView {
        let shown = Binding::controlled(
            Signal::derive_local(move || self.dialog.with(Option::is_some) && !self.embedded.get()),
            move |v: bool| {
                if !v {
                    self.dialog.set(None);
                }
            },
        );
        let confirm = Binding::controlled(
            Signal::derive_local(move || self.removal.with(Option::is_some)),
            |_| {},
        );
        let who = mail
            .account
            .with_value(|a| a.identity())
            .unwrap_or_else(|| text("mail-local-account"));
        AnyView::new(view! {column{
            ModalDialog(open=shown,size=DialogSize::Md){
                column(class="mail-folder-dialog"){
                    {move||self.dialog.get().map(|dialog|match dialog{
                        Dialog::Sieve(panel)=>self.sieve_view(mail,panel),
                        Dialog::Rules(panel)=>self.rule_view(mail,panel),
                        Dialog::Junk(status)=>self.junk_view(mail,status),
                        Dialog::JunkLoading(_)=>AnyView::new(view!{
                            row(class="mail-org-controls") {
                                Spinner(size = 14.0)
                                text(class="mail-org-help"){{text("mail-rules-loading")}}
                            }
                        }),
                        Dialog::Labels(target,choices)=>self.label_view(mail,target,choices),
                        Dialog::Manage=>self.manage_view(mail),Dialog::Pick(p)=>self.pick_view(mail,p),
                        Dialog::Name(old,after)=>self.name_view(mail,old,after),Dialog::History=>self.history_view(mail),
                    })}
                    {move||(!self.notice.get().is_empty()).then(||view!{text(a11y:role=zgui::vocab::Role::Status){{move||self.notice.get()}}})}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.dialog.set(None)){{text("mail-folder-done")}}
                }
            }
            ConfirmDialog(open=confirm,title=Signal::derive_local(move||text(if self.removal.with(|r|r.as_ref().is_some_and(|r|r.whole)){"mail-org-empty"}else{"mail-org-purge"})),
                description=Signal::derive_local(move||self.removal.with(|r|r.as_ref().map(|r|gds::t_untracked!("mail-org-purge-explain",
                    account=who.as_str(),folder=r.target.folder.as_str(),count=r.target.uids.len() as i64
                )).unwrap_or_default())),destructive=true,confirm_label=text("mail-org-purge-confirm"),cancel_label=text("mail-file-cancel"),
                on_decision=UnsyncCallback::new(move|result:DialogDecision|{if let Some(r)=self.removal.try_update(Option::take).flatten() && result.is_confirmed(){self.submit(mail,r.target,if r.whole {Action::EmptyTrash}else{Action::Purge});}}))
        }})
    }
    fn manage_view(self, mail: Mailbox) -> AnyView {
        let folders = mail.folder.available.get();
        let active = mail.folder.active.get();
        let object_mail = mail.account.with_value(|a| a.object_mail());
        let roles=Role::ALL.into_iter().filter(|role|*role!=Role::Sent||!object_mail).map(|role|{
            let current=self.resolve(&folders,role).unwrap_or_else(||text("mail-org-choose-folder"));
            let caption=format!("{} · {current}",role_name(role));
            AnyView::new(view!{Button(variant=ButtonVariant::Ghost,class="mail-org-option",on:click=move |_|self.show(Dialog::Pick(Purpose::Map(role,None)))){{caption}}})
        }).collect::<Vec<_>>();
        let renamable = !active.eq_ignore_ascii_case("INBOX");
        let trash = self.resolve(&folders, Role::Trash);
        let empty=trash.map(|folder|AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||mail.offline.get()),
            on:click=move |_|self.empty_trash(mail,folder.clone())){{text("mail-org-empty")}}}));
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle {{text("mail-org-management")}}
            row(class="mail-org-controls"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get()||mail.offline.get()),on:click=move |_|{
                    self.name.set(String::new());self.show(Dialog::Name(None,None));
                }){{text("mail-org-create")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||!renamable||self.busy.get()||mail.offline.get()),on:click=move |_|{
                    self.name.set(active.clone());self.show(Dialog::Name(Some(active.clone()),None));
                }){{text("mail-org-rename")}}
            }
            {roles}
            text(class="mail-org-help") {{text("mail-org-retention")}}
            {empty}
        }})
    }
    fn name_view(self, mail: Mailbox, old: Option<String>, after: Option<Purpose>) -> AnyView {
        let title = text(if old.is_some() {
            "mail-org-rename"
        } else {
            "mail-org-create"
        });
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle {{title}}
            InputField(label=text("mail-org-folder-name"),placeholder=text("mail-org-folder-name"),value=self.name)
            Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get()||self.name.with(|v|v.trim().is_empty())||mail.offline.get()),
                on:click=move |_|self.folder_edit(mail,old.clone(),self.name.get_untracked(),after.clone())){{text("mail-org-save")}}
        }})
    }
    fn pick_view(self, mail: Mailbox, purpose: Purpose) -> AnyView {
        let role = match &purpose {
            Purpose::Map(role, _) => Some(*role),
            _ => None,
        };
        let source = match &purpose {
            Purpose::Move(t, _) | Purpose::Map(_, Some(t)) => Some(t.folder.clone()),
            _ => None,
        };
        let title = role
            .map(|r| format!("{} · {}", text("mail-org-choose-folder"), role_name(r)))
            .unwrap_or_else(|| text("mail-org-choose-folder"));
        let options=mail.folder.available.get().into_iter().filter(|f|f.selectable && source.as_ref()!=Some(&f.name) && (role.is_none()||!f.name.eq_ignore_ascii_case("INBOX"))).map(|f|{
            let folder=f.name;let tag=folder.clone();let purpose=purpose.clone();
            AnyView::new(view!{Button(variant=ButtonVariant::Ghost,class="mail-org-option",disabled=Signal::derive_local(move||self.busy.get()),
                on:click=move |_|match purpose.clone(){
                    Purpose::Move(target,copy)=>self.submit(mail,target,if copy{Action::Copy(folder.clone())}else{Action::Move(folder.clone())}),
                    Purpose::Map(role,target)=>self.change_mapping(mail,role,Some(folder.clone()),target),
                }){{tag}}})
        }).collect::<Vec<_>>();
        let next = purpose.clone();
        let automatic = match purpose {
            Purpose::Map(role, None) => Some(AnyView::new(
                view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                on:click=move |_|self.change_mapping(mail,role,None,None)){{text("mail-org-automatic")}}},
            )),
            _ => None,
        };
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle {{title}}
            scroll(class="mail-folder-scroll"){column{{options}}}
            {automatic}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||mail.offline.get()||self.busy.get()),
                on:click=move |_|{self.name.set(String::new());self.show(Dialog::Name(None,Some(next.clone())));}){{text("mail-org-create")}}
        }})
    }
    fn history_view(self, mail: Mailbox) -> AnyView {
        let rows = self.journal.get();
        let mut entries = Vec::new();
        for entry in rows {
            let id = entry.id;
            let state = text(match entry.state {
                State::Pending => "mail-org-pending",
                State::Applied => "mail-org-applied",
                State::Failed => "mail-org-failed",
                State::Conflict => "mail-org-conflict",
                State::Uncertain if entry.reviewed => "mail-org-reviewed",
                State::Uncertain => "mail-org-uncertain",
            });
            let action = match &entry.action {
                Action::Seen(true) => text("mail-org-seen"),
                Action::Seen(false) => text("mail-org-unseen"),
                Action::Star(true) => text("mail-org-star"),
                Action::Star(false) => text("mail-org-unstar"),
                Action::Move(name) => format!("{} {name}", text("mail-org-move")),
                Action::GmailArchive(_) => text("mail-org-archive"),
                Action::Copy(name) => format!("{} {name}", text("mail-org-copy")),
                Action::Trash(_) => text("mail-org-trash"),
                Action::Restore => text("mail-org-restore"),
                Action::Purge => text("mail-org-purge"),
                Action::EmptyTrash => text("mail-org-empty"),
                Action::Label(scope, name, apply) => format!(
                    "{} · {} · {name}",
                    text(if *apply {
                        "mail-label-add"
                    } else {
                        "mail-label-remove"
                    }),
                    super::labels::scope_name(*scope)
                ),
            };
            let label = format!("{} · UID {} · {action} · {state}", entry.folder, entry.uid);
            let detail = (!entry.detail.is_empty())
                .then(|| view! {text(class="mail-org-help"){{entry.detail}}});
            let acknowledge=(entry.state==State::Uncertain && !entry.reviewed).then(||AnyView::new(view!{
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()),
                       on:click=move |_|self.acknowledge(mail,id)){{text("mail-org-acknowledge")}}
            }));
            let retry=(entry.state==State::Failed).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||mail.offline.get()),on:click=move |_|self.retry(mail,id)){{text("mail-org-retry")}}}));
            entries.push(AnyView::new(
                view! {column(class="mail-org-log-entry"){text{{label}} {detail} {retry} {acknowledge}}},
            ));
        }
        if entries.is_empty() {
            entries.push(AnyView::new(
                view! {text(class="mail-org-help"){{text("mail-org-no-history")}}},
            ));
        }
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            DialogTitle {{text("mail-org-history")}}
            scroll(class="mail-folder-scroll"){column{{entries}}}
        }})
    }
}
