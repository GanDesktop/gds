mod drafts;
mod tools;
use super::*;
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps},
    field::{InputFieldProps, TextareaFieldProps},
    icon::IconName,
    page::{
        ContentPageProps, PageActionsProps, PageContentProps, PageHeaderProps, PageNoticeProps,
        PageTitleProps,
    },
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
                let _id = self.local.active.get();
                self.editor_view(mail)
            }
        })
    }
    fn editor_view(self, mail: Mailbox) -> AnyView {
        self.check_send_permission(mail);
        let completion = super::recipients::Completion::new();
        mail.contacts.refresh(mail);
        let disabled = Signal::derive_local(move || self.loading.get());
        let schedule_disabled = Signal::derive_local(move || {
            self.send_notice.get().is_some()
                || self.loading.get()
                || self.sending.get()
                || self.importing.get().is_some()
        });

        let protection_open = RwSignal::new(self.form.protection.get_untracked().enabled());
        let expanded = RwSignal::new(
            self.form.cc.with_untracked(|v| !v.is_empty())
                || self.form.bcc.with_untracked(|v| !v.is_empty()),
        );
        // The native editor paints each IME candidate and reports that provisional
        // string as an Input. Keep it in the editor until a commit or settled Change.
        let provisional = zgui::reactive::StoredValue::new_local(false);
        let subject_input = NodeRef::new();
        let subject = self.binding(self.form.subject);
        let drop_attrs = self.drop_attrs();

        let body = self.binding(self.form.body);
        let editor = super::editor::Editor::new(self);
        mail.keys.install_editor(editor.node, self.loading);
        let rich = super::rich::Controls::new(editor);
        let snippets = super::snippets::Picker::new(self, mail, editor);
        let spelling = super::spelling::Checker::new(mail, editor);
        AnyView::new(view! {
            ContentPage(class = "mail-compose-page", {..drop_attrs}) {
                PageHeader(class="mail-compose-header mail-editor-heading") {
                    IconButton(icon=IconName::ArrowLeft, label=text("mail-drafts"), on:click=move |_|self.open_folder())
                    PageTitle {{move || if self.form.thread.with(|t| t.in_reply_to.is_some()) {
                        text("mail-reply")
                    } else {
                        text("mail-compose-new-message")
                    }}}
                    PageActions {
                        IconButton(icon=IconName::Shield, size=ButtonSize::IconSm,
                            label=Signal::derive_local(move || if self.form.protection.get().enabled() {
                                gds::t!("mail-crypto-settings-active", mode=text(self.protection_choice()))
                            } else { text("mail-crypto-settings") }),
                            active=Signal::derive_local(move || self.form.protection.get().enabled()),
                            a11y:expanded=move || protection_open.get(),
                            on:click=move |_| { completion.close(); protection_open.update(|open| *open = !*open); })
                        row(class="mail-editor-send-group") {
                            Button(class="mail-editor-send", icon=IconName::Send, size=ButtonSize::Sm,
                                disabled=Signal::derive_local(move || self.send_notice.get().is_some() || self.loading.get() || self.importing.get()==Some(self.local.active.get())),
                                loading=Signal::derive_local(move || self.sending.get()),
                                on:click=move |_|self.send(mail,false)) {{text("mail-send-now")}}
                            IconButton(class="mail-editor-later", variant=ButtonVariant::Default, icon=IconName::ChevronDown, label=text("mail-send-later"), size=ButtonSize::IconSm,
                                active=Signal::derive_local(move ||self.scheduling.get()), a11y:expanded=move ||self.scheduling.get(),
                                disabled=schedule_disabled, on:click=move |_|{
                                    if !schedule_disabled.get_untracked() {
                                        completion.close();
                                        self.scheduling.update(|v| *v = !*v);
                                    }
                                })
                        }
                        {self.editor_options(mail,completion)}
                    }
                }
                {move || protection_open.get().then(|| self.protection_row(mail))}
                {move || (self.send_notice.get().is_none() && self.scheduling.get()).then(||self.timing(mail))}
                {move || self.send_notice.get().map(|reason| AnyView::new(view!{
                    PageNotice(a11y:role=Role::Status) {{text(reason)}}
                }))}
                {move || self.loading.get().then(|| AnyView::new(view! {
                    PageNotice(a11y:role = Role::Status) {{text("mail-draft-loading")}}
                }))}
                {move || self.local.error.get().map(|msg| AnyView::new(view! {
                    PageNotice(a11y:role = Role::Alert) {
                        text {{msg}}
                        {move||self.local.store.get().is_some().then(||AnyView::new(view!{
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
                PageContent(class = "mail-compose-sheet",
                    on:ime_preedit = move |_| provisional.set_value(true),
                    on:input:capture = move |event| {
                        if provisional.get_value() {
                            provisional.set_value(false);
                            event.stop_propagation();
                        }
                    }) {
                    column(class = "mail-compose-fields") {
                        {self.identity_selector()}
                        {completion.field(mail,"mail-to",self.form.to,Some(expanded))}
                        {move||expanded.get().then(||view!{column(class="mail-compose-copies"){
                            {completion.field(mail,"mail-cc",self.form.cc,None)}
                            {completion.field(mail,"mail-bcc",self.form.bcc,None)}
                        }})}
                    }
                    row(class="mail-compose-title-row", on:click=move |_|subject_input.focus()) {
                        InputField(node_ref=subject_input, class="mail-compose-subject", value=subject, label=text("mail-subject"),
                            placeholder=text("mail-subject"), on:focus_in=move |_|completion.close(),
                            on:change=move |ev|subject.write(ev.value.to_string()), disabled=disabled)
                    }
                    row(class="mail-compose-writing-tools",a11y:label=text("mail-compose-tools")) {
                        Button(icon=IconName::Files, size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                            disabled=Signal::derive_local(move ||self.loading.get() || self.importing.get().is_some() || self.sending.get()),
                            on:click=move |_|self.choose_files()) {{text("mail-compose-attach")}}
                        box(class="mail-compose-divider") {}
                        {rich.launcher()}
                        {tools::writing_tools(snippets,spelling)}
                    }
                    {rich.toolbar()}
                    {self.attachment_list()}
                    {move||(!self.form.clouds.with(Vec::is_empty)).then(||AnyView::new(view!{
                        Button(variant=ButtonVariant::Outline,size=ButtonSize::Sm,on:click=move |_|self.cloud.show(mail)){{
                            move||format!("{} ({})",text("mail-cloud-title"),self.form.clouds.with(Vec::len))
                        }}
                    }))}
                    column(class = "mail-compose-body") {
                        TextareaField(node_ref=editor.node,class="mail-compose-editor",value=body,label=text("mail-message"),
                            on:key_down:capture=move |ev|{if !rich.paste_key(ev){editor.key(ev);}},
                            placeholder=text("mail-compose-body-placeholder"),disabled=disabled,
                            on:focus_in=move |_|completion.close(),on:change=move |event| body.write(event.value.to_string())) {}
                        {move || self.form.selected_identity.get().filter(|item| !item.signature.is_empty()).map(|item| view! {
                            column(class="mail-compose-signature") {
                                text(class="mail-compose-body-label") {{text("mail-identity-signature")}}
                                text {{item.signature}}
                            }
                        })}
                    }
                }
                {rich.dialogs()}
                {snippets.dialog()}
                {spelling.dialog()}
                {self.cloud.dialog(self,mail)}
            }
        })
    }

    fn check_send_permission(self, mail: Mailbox) {
        let account = self.account.get_value();
        if account.ews().is_some_and(|ews| !ews.send) {
            self.send_notice.set(Some("mail-compose-ews-send-off"));
            return;
        }
        let transport::Account::Saved(profile) = account else {
            return;
        };
        let Some(graph) = profile.settings.graph() else {
            return;
        };
        let reason = if graph.mailbox.is_some() {
            "mail-compose-graph-shared-send-off"
        } else {
            "mail-compose-graph-send-off"
        };
        if !graph.send {
            self.send_notice.set(Some(reason));
            return;
        }
        self.send_notice.set(Some("mail-compose-checking-consent"));
        let editor = StoredValue::new_local(());
        mail.tasks.run_blocking(
            "Read saved Graph sending permission",
            move || crate::features::accounts::oauth::cached_graph_send(&profile),
            move |result| {
                if editor.try_get_value().is_some() {
                    // If the keyring is unavailable, submission still checks the live grant.
                    self.send_notice
                        .set(matches!(result, Ok(false)).then_some(reason));
                }
            },
        );
    }
}
