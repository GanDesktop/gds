use super::*;
use crate::features::identities::book;
use gds::ui::{
    FormFieldProps, SelectFieldProps, SelectOption,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::{InputFieldProps, TextareaFieldProps},
    page::{ContentPageProps, PageHeaderProps, PageTitleProps},
};

impl Draft {
    pub(in crate::pages::mailbox) fn manage_identities(self) {
        self.restore();
        self.visible.set(true);
        self.managing_identities.set(true);
    }

    pub(super) fn identity_selector(self) -> AnyView {
        let has_sender = self.account.with_value(|a| a.sender_address().is_some());
        if !has_sender {
            return AnyView::new(view! {column {}});
        }
        let selected = Binding::controlled(
            Signal::derive_local(move || {
                if let Some(item) = self.form.selected_identity.get() {
                    return item.id.to_string();
                }
                if let Some(address) = self.form.sender_hint.get() {
                    return self.identities.with(|items| {
                        items
                            .iter()
                            .find(|i| {
                                crate::entities::identity::mailbox(&i.from)
                                    .is_ok_and(|v| v.eq_ignore_ascii_case(&address))
                            })
                            .map(|i| i.id.to_string())
                            .unwrap_or_default()
                    });
                }
                Uuid::nil().to_string()
            }),
            move |value| {
                if let Some(item) = self
                    .identities
                    .with_untracked(|v| v.iter().find(|i| i.id.to_string() == value).cloned())
                {
                    self.form.sender_hint.set(None);
                    self.form.selected_identity.set(Some(item));
                    self.edited();
                }
            },
        );
        let options = Signal::derive_local(move || {
            let mut rows = self.identities.get();
            if let Some(saved) = self.form.selected_identity.get() {
                if let Some(row) = rows.iter_mut().find(|row| row.id == saved.id) {
                    *row = saved;
                } else {
                    rows.push(saved);
                }
            }
            rows.into_iter()
                .map(|i| SelectOption::new(i.id.to_string(), i.from))
                .collect::<Vec<_>>()
        });
        AnyView::new(view! {
            row(class="mail-compose-row mail-compose-identity") {
                text(class="mail-compose-label") {{text("mail-from")}}
                SelectField(
                    value = selected,
                    options = options,
                    label = text("mail-from"),
                    class = "mail-identity-trigger",
                )
            }
        })
    }

    pub(super) fn identity_manager(self, mail: Mailbox) -> AnyView {
        let editing = RwSignal::new_local(None::<Identity>);
        let notice = RwSignal::new(String::new());
        let busy = RwSignal::new(true);
        let account = self.account.get_value();
        mail.tasks.run_blocking(
            "Read sender identities",
            move || book(&account)?.list(),
            move |result| {
                if notice.try_get_untracked().is_some() {
                    busy.set(false);
                    match result {
                        Ok(rows) => self.identities.set(rows),
                        Err(error) => notice.set(format!("{error:#}")),
                    }
                }
            },
        );
        let page = Manager {
            draft: self,
            mail,
            editing,
            notice,
            busy,
        };
        AnyView::new(view! {
            ContentPage(class="mail-compose-page"){
                PageHeader(class="mail-compose-header"){
                    PageTitle {{text("mail-identities")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_| self.managing_identities.set(false)) {{text("mail-close")}}
                }
                column(class="mail-identity-page") {
                    {move || (!notice.get().is_empty()).then(||view!{text(a11y:role=Role::Alert) {{move||notice.get()}}})}
                    for selected in move || [editing.get()], key=|v:&Option<Identity>|v.as_ref().map(|i|i.id) {
                        {match selected { Some(item) => page.form(item), None => page.list() }}
                    }
                }
            }
        })
    }
}

#[derive(Clone, Copy)]
struct Manager {
    draft: Draft,
    mail: Mailbox,
    editing: RwSignal<Option<Identity>, LocalStorage>,
    notice: RwSignal<String>,
    busy: RwSignal<bool>,
}
impl Manager {
    fn list(self) -> AnyView {
        let busy = Signal::derive_local(move || self.busy.get());
        AnyView::new(view! {column(class="mail-identity-list"){
            {move || self.draft.identities.get().into_iter().map(|item|{
                let from=item.from.clone();
                view!{Button(class="mail-identity-entry",disabled=busy,variant=ButtonVariant::Outline,on:click=move |_|{
                    self.notice.set(String::new()); self.editing.set(Some(item.clone()));
                }) {{from}}}.into_view()
            }).collect::<Vec<_>>()}
            Button(class="mail-identity-entry",disabled=busy,size=ButtonSize::Sm,on:click=move |_|{
                self.notice.set(String::new());
                self.editing.set(Some(Identity {id:Uuid::new_v4(),..Identity::primary(String::new())}));
            }) {{text("mail-identity-add")}}
        }})
    }
    fn form(self, previous: Identity) -> AnyView {
        let from = RwSignal::new_local(previous.from.clone());
        let reply = RwSignal::new_local(previous.reply_to.clone());
        let envelope = RwSignal::new_local(previous.envelope.clone());
        let signature = RwSignal::new_local(previous.signature.clone());
        let removable = !previous.id.is_nil() && previous.revision > 0;
        let primary = previous.id.is_nil();
        let old = StoredValue::new_local(previous);
        let busy = Signal::derive_local(move || self.busy.get());
        let confirm_remove = RwSignal::new(false);
        fn line(
            label: &'static str,
            value: RwSignal<String, LocalStorage>,
            locked: bool,
        ) -> AnyView {
            let title = text(label);
            let input = NodeRef::new();
            let label_ref = NodeRef::new();
            let value =
                Binding::controlled(Signal::derive_local(move || value.get()), move |next| {
                    value.set(next)
                });
            AnyView::new(view! {
                FormField(
                    label = title.clone(),
                    label_ref = label_ref,
                    for_control = input,
                    class = "mail-identity-field",
                ) {
                    InputField(
                        node_ref = input,
                        labelled_by = label_ref,
                        label = title,
                        value = value,
                        read_only = locked,
                    )
                }
            })
        }
        let signature_value =
            Binding::controlled(Signal::derive_local(move || signature.get()), move |next| {
                signature.set(next)
            });
        let sig_input = NodeRef::new();
        let sig_label = NodeRef::new();
        AnyView::new(view! {column(class="mail-identity-form") {
            {line("mail-from",from,primary)}
            {line("mail-identity-reply-to",reply,false)}
            {line("mail-identity-envelope",envelope,false)}
            FormField(
                label = text("mail-identity-signature"),
                label_ref = sig_label,
                for_control = sig_input,
                class = "mail-identity-field",
            ) {
                TextareaField(
                    node_ref = sig_input,
                    labelled_by = sig_label,
                    label = text("mail-identity-signature"),
                    value = signature_value,
                    class = "mail-identity-signature",
                )
            }
            row(class="mail-identity-actions"){
                Button(size=ButtonSize::Sm,disabled=busy,on:click=move |_|{
                    let item=Identity {from:from.get_untracked(),reply_to:reply.get_untracked(),envelope:envelope.get_untracked(),
                        signature:signature.get_untracked(),..old.get_value()};
                    self.change(item,false);
                }) {{text("mail-identity-save")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|{
                    self.notice.set(String::new());self.editing.set(None);
                }) {{text("mail-file-cancel")}}
                {removable.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|confirm_remove.set(true)) {{text("mail-identity-remove")}}}))}
            }
            {move || confirm_remove.get().then(||view!{row(class="mail-identity-actions"){
                text {{old.with_value(|v|v.from.clone())}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=busy,on:click=move |_|self.change(old.get_value(),true)) {{text("mail-identity-confirm-remove")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|confirm_remove.set(false)) {{text("mail-file-cancel")}}
            }})}
        }})
    }

    fn change(self, item: Identity, remove: bool) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set(String::new());
        let account = self.draft.account.get_value();
        self.mail.tasks.run_blocking(
            "Save sender identities",
            move || {
                let mut db = book(&account)?;
                let updated = if remove {
                    db.remove(&item)?;
                    None
                } else {
                    Some(db.save(item)?)
                };
                Ok((db.list()?, updated))
            },
            move |result| {
                if self.busy.try_get_untracked().is_none() {
                    return;
                }
                self.busy.set(false);
                match result {
                    Err(error) => self.notice.set(format!("{error:#}")),
                    Ok((rows, updated)) => {
                        self.draft.identities.set(rows);
                        if let Some(item) = updated
                            && self
                                .draft
                                .form
                                .selected_identity
                                .with_untracked(|v| v.as_ref().is_some_and(|v| v.id == item.id))
                        {
                            self.draft.form.selected_identity.set(Some(item));
                            self.draft.edited();
                        }
                        self.editing.set(None);
                    }
                }
            },
        );
    }
}
