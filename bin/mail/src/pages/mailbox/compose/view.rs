use super::*;
use gds::ui::{
    button::{ButtonProps, ButtonSize, IconButtonProps},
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
    fn folder_view(self) -> AnyView {
        AnyView::new(view! {
            ContentPage(class="mail-compose-page"){
                PageHeader(class="mail-compose-header"){
                    PageTitle() {{text("mail-drafts")}}
                }
                column(class="mail-compose-drafts"){
                    {move || self.entries.with(|entries|{
                        if entries.is_empty(){return vec![AnyView::new(view!{text(class="mail-compose-hint"){{text("mail-compose-no-drafts")}}})];}
                        entries.iter().map(|entry|{
                            let id=entry.id;
                            let title=if entry.fields.subject.is_empty(){text("mail-no-subject")}else{entry.fields.subject.clone()};
                            let recipient= [&entry.fields.to,&entry.fields.cc,&entry.fields.bcc].into_iter().find(|v|!v.is_empty()).cloned().unwrap_or_default();
                            AnyView::new(view!{Button(variant=gds::ui::button::ButtonVariant::Ghost,class="mail-compose-draft-row",on:click=move |_| {
                                let saved=self.entries.with_untracked(|items|items.iter().find(|e|e.id==id).map(|e|e.fields.clone()));
                                if let Some(fields)=saved{self.activate(id,fields);}
                            }){column(class="mail-compose-draft-summary"){text {{title}} text(class="mail-compose-hint") {{recipient}}}}})
                        }).collect()
                    })}
                }
            }
        })
    }
    fn editor_view(self, mail: Mailbox) -> AnyView {
        let disabled = Signal::derive_local(move || self.loading.get());

        let expanded = RwSignal::new(
            self.cc.with_untracked(|v| !v.is_empty()) || self.bcc.with_untracked(|v| !v.is_empty()),
        );
        // The native editor paints each IME candidate and reports that provisional
        // string as an Input. Keep it in the editor until a commit or settled Change.
        let provisional = zgui::reactive::StoredValue::new_local(false);
        let header_field = move |key: &'static str,
                                 field: RwSignal<String, LocalStorage>,
                                 toggle: bool| {
            let label = NodeRef::new();
            let input = NodeRef::new();
            let value = self.binding(field);
            view! {
                row(class = "mail-compose-row") {
                    FieldLabel(node_ref = label, class = "mail-compose-label", on:click = move |_| input.focus()) {{text(key)}}
                    InputField(
                        class = "mail-compose-input",
                        compact = true,
                        value = value,
                        on:change = move |event| value.write(event.value.to_string()),
                        labelled_by = label,
                        node_ref = input,
                        disabled = disabled,
                    ) {}
                    {toggle.then(||AnyView::new(view!{
                        Button(size=ButtonSize::Sm,variant=gds::ui::button::ButtonVariant::Ghost,
                            a11y:expanded=move || expanded.get(),on:click=move |_|expanded.update(|v| *v = !*v)) {{text("mail-compose-cc-bcc")}}
                    }))}
                }
            }
        };
        let drop_attrs = self.drop_attrs();
        let body_label = NodeRef::new();
        let body_input = NodeRef::new();
        let body = self.binding(self.body);
        AnyView::new(view! {
            ContentPage(class = "mail-compose-page", {..drop_attrs}) {
                PageHeader(class = "mail-compose-header") {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-drafts"), on:click = move |_| self.open_folder())
                    PageTitle() {{text("mail-compose")}}
                    PageActions() {
                        IconButton(icon=IconName::Trash, label=text("mail-compose-discard"),
                            disabled=Signal::derive_local(move||self.sending.get() || self.importing.get().is_some()), on:click=move |_|self.confirm.set(Some(Confirm::Discard)))
                        IconButton(icon=IconName::Plus, label=text("mail-compose-attach"),
                            disabled=Signal::derive_local(move||self.loading.get() || self.importing.get().is_some() || self.sending.get()),on:click=move |_| self.choose_files())
                        Button(icon = IconName::Send, size = ButtonSize::Sm, disabled = Signal::derive_local(move||self.loading.get() || self.importing.get()==Some(self.active.get())),
                            loading = Signal::derive_local(move || self.sending.get()),
                            on:click = move |_| self.send(mail,false)) {{text("mail-send")}}
                    }
                }
                {move || self.loading.get().then(|| AnyView::new(view! {
                    PageNotice(a11y:role = Role::Status) {{text("mail-draft-loading")}}
                }))}
                {move || self.error.get().map(|msg| AnyView::new(view! {
                    PageNotice(a11y:role = Role::Alert) {{msg}}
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
                        {header_field("mail-to",self.to,true)}
                        {move||expanded.get().then(||view!{column(class="mail-compose-copies"){
                            {header_field("mail-cc",self.cc,false)}
                            {header_field("mail-bcc",self.bcc,false)}
                        }})}
                        {header_field("mail-subject",self.subject,false)}
                    }
                    {self.attachment_list()}
                    column(class = "mail-compose-body") {
                        FieldLabel(node_ref = body_label, class = "mail-compose-body-label",
                            on:click = move |_| body_input.focus()) {{text("mail-message")}}
                        TextareaField(class = "mail-compose-editor", value = body,
                            on:change = move |event| body.write(event.value.to_string()),
                            labelled_by = body_label, node_ref = body_input, disabled = disabled) {}
                        {move || self.selected_identity.get().filter(|item| !item.signature.is_empty()).map(|item| view! {
                            column(class="mail-compose-signature") {
                                text(class="mail-compose-body-label") {{text("mail-identity-signature")}}
                                text {{item.signature}}
                            }
                        })}
                    }
                }
            }
        })
    }
}
