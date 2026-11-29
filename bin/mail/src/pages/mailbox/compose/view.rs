mod drafts;
use super::*;
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps},
    field::{FieldLabelProps, InputFieldProps, TextareaFieldProps},
    icon::IconName,
    page::{ContentPageProps, PageActionsProps, PageHeaderProps, PageNoticeProps, PageTitleProps},
};

impl Draft {
    pub(in crate::pages::mailbox) fn view(self, mail: Mailbox) -> AnyView {
        AnyView::new(move || {
            if self.managing_identities.get() {
                self.identity_manager(mail)
            } else if self.queue.open.get() {
                self.queue.view(mail)
            } else if self.folder.get() {
                self.folder_view()
            } else {
                let _id = self.active.get();
                self.editor_view(mail)
            }
        })
    }
    fn editor_view(self, mail: Mailbox) -> AnyView {
        let completion = super::recipients::Completion::new();
        mail.contacts.refresh(mail);
        let disabled = Signal::derive_local(move || self.loading.get());

        let expanded = RwSignal::new(
            self.cc.with_untracked(|v| !v.is_empty()) || self.bcc.with_untracked(|v| !v.is_empty()),
        );
        // The native editor paints each IME candidate and reports that provisional
        // string as an Input. Keep it in the editor until a commit or settled Change.
        let provisional = zgui::reactive::StoredValue::new_local(false);
        let subject_label = NodeRef::new();
        let subject_input = NodeRef::new();
        let subject = self.binding(self.subject);
        let drop_attrs = self.drop_attrs();

        let body = self.binding(self.body);
        let snippets = super::snippets::Picker::new(self, mail);
        AnyView::new(view! {
            ContentPage(class = "mail-compose-page", {..drop_attrs}) {
                PageHeader(class = "mail-compose-header") {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-drafts"), on:click = move |_| self.open_folder())
                    PageTitle {{move ||if self.thread.with(|t|t.in_reply_to.is_some()) {text("mail-reply")}else{text("mail-compose")}}}
                    PageActions {
                        IconButton(icon=IconName::Trash,label=text("mail-compose-discard"),
                            disabled=Signal::derive_local(move||self.sending.get() || self.importing.get().is_some()),
                            on:click=move |_|self.confirm.set(Some(Confirm::Discard)))
                    }
                }
                {move || self.loading.get().then(|| AnyView::new(view! {
                    PageNotice(a11y:role = Role::Status) {{text("mail-draft-loading")}}
                }))}
                {move || self.error.get().map(|msg| AnyView::new(view! {
                    PageNotice(a11y:role = Role::Alert) {
                        text {{msg}}
                        {move||self.store.get().is_some().then(||AnyView::new(view!{
                            Button(size=ButtonSize::Sm,on:click=move |_|self.edited()){{text("mail-storage-draft-retry")}}
                        }))}
                    }
                }))}
                {move || self.confirm.get().map(|action|{
                    let (msg,accept)=if action==Confirm::Discard{(text("mail-compose-confirm-discard"),text("mail-compose-discard"))}else{(self.warning().unwrap_or_default(),text("mail-compose-send-anyway"))};
                    AnyView::new(view! {row(class="mail-compose-confirm",a11y:role=Role::Alert){
                        text {{msg}}
                        Button(size=ButtonSize::Sm, on:click=move |_|{if action==Confirm::Send{self.send(mail,true)}else{self.discard()}}) {{accept}}
                        Button(size=ButtonSize::Sm, variant=gds::ui::button::ButtonVariant::Ghost,on:click=move |_| self.confirm.set(None)) {{text("mail-compose-continue")}}
                    }})
                })}
                column(class = "mail-compose-sheet",
                    on:ime_preedit = move |_| provisional.set_value(true),
                    on:input:capture = move |event| {
                        if provisional.get_value() {
                            provisional.set_value(false);
                            event.stop_propagation();
                        }
                    }) {
                    column(class = "mail-compose-fields") {
                        {self.identity_selector()}
                        {completion.field(mail,"mail-to",self.to,Some(expanded))}
                        {move||expanded.get().then(||view!{column(class="mail-compose-copies"){
                            {completion.field(mail,"mail-cc",self.cc,None)}
                            {completion.field(mail,"mail-bcc",self.bcc,None)}
                        }})}
                        row(class="mail-compose-row"){
                            FieldLabel(node_ref=subject_label,class="mail-compose-label",on:click=move |_|subject_input.focus()) {{text("mail-subject")}}
                            InputField(node_ref=subject_input,class="mail-compose-input mail-compose-subject",compact=true,value=subject,labelled_by=subject_label,
                                on:focus_in=move |_|completion.close(),on:change=move|ev|subject.write(ev.value.to_string()),disabled=disabled)
                        }
                    }
                    {self.attachment_list()}
                    column(class = "mail-compose-body") {
                        TextareaField(node_ref=snippets.editor,class="mail-compose-editor",value=body,label=text("mail-message"),
                            on:key_down:capture=move |ev|snippets.key(ev),
                            placeholder=text("mail-compose-body-placeholder"),disabled=disabled,
                            on:focus_in=move |_|completion.close(),on:change=move |event| body.write(event.value.to_string())) {}
                        {move || self.selected_identity.get().filter(|item| !item.signature.is_empty()).map(|item| view! {
                            column(class="mail-compose-signature") {
                                text(class="mail-compose-body-label") {{text("mail-identity-signature")}}
                                text {{item.signature}}
                            }
                        })}
                    }
                }
                row(class="mail-compose-footer"){
                    Button(icon=IconName::Send,size=ButtonSize::Sm,
                        disabled=Signal::derive_local(move||self.loading.get() || self.importing.get()==Some(self.active.get())),
                        loading=Signal::derive_local(move||self.sending.get()),
                        on:click=move |_|self.send(mail,false)) {{text("mail-send")}}
                    box(class="mail-compose-divider") {}
                    Button(icon=IconName::Files,size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                        disabled=Signal::derive_local(move||self.loading.get() || self.importing.get().is_some() || self.sending.get()),
                        on:click=move |_|self.choose_files()) {{text("mail-compose-attach")}}
                    {snippets.launcher()}
                    Button(icon=IconName::Users,size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                        on:click=move |_|{completion.close();mail.contacts.show(mail);}) {{text("mail-contacts")}}
                }
                {snippets.dialog()}
            }
        })
    }
}
