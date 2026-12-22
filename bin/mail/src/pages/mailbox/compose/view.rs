mod drafts;
mod tools;
use super::*;
use gds::ui::{
    BannerTone, InlineBannerProps, SeparatorOrientation, SeparatorProps,
    button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps},
    dialog::{ConfirmDialogProps, DialogDecision, DialogSize},
    field::{InputFieldProps, TextareaFieldProps},
    icon::IconName,
    menu::{AnchoredMenuProps, MenuModel, render_entries},
    page::{
        ContentPageProps, PageActionsProps, PageContentProps, PageHeaderProps, PageNoticeProps,
        PageTitleProps,
    },
    time::Timestamp,
};
use zgui::reactive::UnsyncCallback;
use zgui_ui_primitives::{Align, Placement, Side};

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
        let send_disabled = Signal::derive_local(move || {
            self.send_notice.get().is_some()
                || self.loading.get()
                || self.importing.get() == Some(self.local.active.get())
        });
        let schedule_disabled = Signal::derive_local(move || {
            self.send_notice.get().is_some()
                || self.loading.get()
                || self.sending.get()
                || self.importing.get().is_some()
        });
        let attach_disabled = Signal::derive_local(move || {
            self.loading.get() || self.importing.get().is_some() || self.sending.get()
        });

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

        let attach_anchor = NodeRef::new();
        let attach_open = RwSignal::new_local(false);
        let attach_entries = move || {
            let mut menu = MenuModel::new();
            menu.item(
                text("mail-compose-attach-local"),
                Some(IconName::Paperclip),
                None,
                attach_disabled.get(),
                false,
                UnsyncCallback::new(move |_| {
                    attach_open.set(false);
                    completion.close();
                    self.choose_files();
                }),
            );
            menu.item(
                text("mail-cloud-title"),
                Some(IconName::Upload),
                None,
                self.sending.get(),
                false,
                UnsyncCallback::new(move |_| {
                    attach_open.set(false);
                    completion.close();
                    self.cloud.show(mail);
                }),
            );
            render_entries(menu.entries)
        };

        let confirm_open = Binding::controlled(
            Signal::derive_local(move || self.confirm.get().is_some()),
            move |open: bool| {
                if !open {
                    self.confirm.set(None);
                }
            },
        );
        let confirm_title = Signal::derive_local(move || match self.confirm.get() {
            Some(Confirm::Discard) => text("mail-compose-discard-title"),
            _ => text("mail-compose-send-warning-title"),
        });
        let confirm_description = Signal::derive_local(move || match self.confirm.get() {
            Some(Confirm::Discard) => text("mail-compose-confirm-discard"),
            Some(Confirm::Send) => self.warning().unwrap_or_default(),
            None => String::new(),
        });
        let confirm_label = Signal::derive_local(move || match self.confirm.get() {
            Some(Confirm::Discard) => text("mail-compose-discard"),
            _ => text("mail-compose-send-anyway"),
        });
        let confirm_icon = Signal::derive_local(move || match self.confirm.get() {
            Some(Confirm::Discard) => Some(IconName::Trash),
            Some(Confirm::Send) => Some(IconName::TriangleAlert),
            None => None,
        });
        let confirm_primary_icon = Signal::derive_local(move || match self.confirm.get() {
            Some(Confirm::Discard) => IconName::Trash,
            _ => IconName::Send,
        });
        let confirm_destructive =
            Signal::derive_local(move || self.confirm.get() == Some(Confirm::Discard));

        AnyView::new(view! {
            ContentPage(class = "mail-compose-page", {..drop_attrs}) {
                row(class = "mail-compose-split") {
                    column(class = "mail-compose-main") {
                        {move || self.send_notice.get().map(|reason| AnyView::new(view! {
                            box(class = "mail-compose-banner") {
                                InlineBanner(tone = BannerTone::Warning, compact = true, summary = text(reason))
                            }
                        }))}
                        {move || self.loading.get().then(|| AnyView::new(view! {
                            box(class = "mail-compose-banner") {
                                InlineBanner(tone = BannerTone::Info, compact = true, summary = text("mail-draft-loading"))
                            }
                        }))}
                        {move || self.local.error.get().map(|msg| AnyView::new(view! {
                            box(class = "mail-compose-banner") {
                                InlineBanner(
                                    tone = BannerTone::Error,
                                    compact = true,
                                    summary = msg,
                                    actions = AnyView::new(move || {
                                        self.local.store.get().is_some().then(|| AnyView::new(view! {
                                            Button(size = ButtonSize::Sm, on:click = move |_| self.edited()) {{text("mail-storage-draft-retry")}}
                                        }))
                                    }),
                                )
                            }
                        }))}
                        PageContent(
                            class = "mail-compose-sheet",
                            on:ime_preedit = move |_| provisional.set_value(true),
                            on:input:capture = move |event| {
                                if provisional.get_value() {
                                    provisional.set_value(false);
                                    event.stop_propagation();
                                }
                            },
                        ) {
                            column(class = "mail-compose-fields") {
                                {self.identity_selector()}
                                {completion.field(mail, "mail-to", self.form.to, Some(expanded))}
                                {move || expanded.get().then(|| view! {
                                    column(class = "mail-compose-copies") {
                                        {completion.field(mail, "mail-cc", self.form.cc, None)}
                                        {completion.field(mail, "mail-bcc", self.form.bcc, None)}
                                    }
                                })}
                            }
                            row(class = "mail-compose-title-row", on:click = move |_| subject_input.focus()) {
                                InputField(
                                    node_ref = subject_input,
                                    class = "mail-compose-subject",
                                    value = subject,
                                    label = text("mail-subject"),
                                    placeholder = text("mail-subject"),
                                    on:focus_in = move |_| completion.close(),
                                    on:change = move |ev| subject.write(ev.value.to_string()),
                                    disabled = disabled,
                                )
                            }
                            row(class = "mail-compose-writing-tools", a11y:label = text("mail-compose-tools")) {
                                {rich.launcher()}
                                Separator(orientation = SeparatorOrientation::Vertical, class = "mail-compose-divider") {}
                                {tools::writing_tools(snippets, spelling)}
                            }
                            {rich.toolbar()}
                            {self.attachment_list()}
                            {move || (!self.form.clouds.with(Vec::is_empty)).then(|| AnyView::new(view! {
                                row(class = "mail-compose-attachments") {
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Sm,
                                        icon = IconName::Upload,
                                        on:click = move |_| self.cloud.show(mail),
                                    ) {{
                                        move || format!("{} ({})", text("mail-cloud-title"), self.form.clouds.with(Vec::len))
                                    }}
                                }
                            }))}
                            column(class = "mail-compose-body") {
                                TextareaField(
                                    node_ref = editor.node,
                                    class = "mail-compose-editor",
                                    value = body,
                                    label = text("mail-message"),
                                    on:key_down:capture = move |ev| {
                                        if !rich.paste_key(ev) {
                                            editor.key(ev);
                                        }
                                    },
                                    placeholder = text("mail-compose-body-placeholder"),
                                    disabled = disabled,
                                    on:focus_in = move |_| completion.close(),
                                    on:change = move |event| body.write(event.value.to_string()),
                                ) {}
                                {move || self.form.selected_identity.get().filter(|item| !item.signature.is_empty()).map(|item| view! {
                                    column(class = "mail-compose-signature") {
                                        text(class = "mail-compose-body-label") {{text("mail-identity-signature")}}
                                        text {{item.signature}}
                                    }
                                })}
                            }
                        }
                        {move || (self.send_notice.get().is_none() && self.scheduling.get()).then(|| self.timing(mail))}
                        row(class = "mail-compose-action-bar") {
                            row(class = "mail-compose-action-left") {
                                row(class = "mail-editor-send-group") {
                                    Button(
                                        class = "mail-editor-send",
                                        icon = IconName::Send,
                                        disabled = send_disabled,
                                        loading = Signal::derive_local(move || self.sending.get()),
                                        on:click = move |_| self.send(mail, false),
                                    ) {{text("mail-send-now")}}
                                    IconButton(
                                        class = "mail-editor-later",
                                        variant = ButtonVariant::Default,
                                        size = ButtonSize::IconLg,
                                        icon = Signal::derive_local(move || {
                                            if self.scheduling.get() {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronUp
                                            }
                                        }),
                                        label = text("mail-send-later"),
                                        active = Signal::derive_local(move || self.scheduling.get()),
                                        a11y:expanded = move || self.scheduling.get(),
                                        disabled = schedule_disabled,
                                        on:click = move |_| {
                                            if !schedule_disabled.get_untracked() {
                                                completion.close();
                                                self.scheduling.update(|v| *v = !*v);
                                            }
                                        },
                                    )
                                }
                                box {
                                    Button(
                                        node_ref = attach_anchor,
                                        variant = ButtonVariant::Outline,
                                        icon = IconName::Paperclip,
                                        disabled = attach_disabled,
                                        active = Signal::derive_local(move || attach_open.get()),
                                        a11y:has_popup = zgui::vocab::HasPopup::Menu,
                                        a11y:expanded = move || attach_open.get(),
                                        on:click = move |_| {
                                            completion.close();
                                            attach_open.update(|v| *v = !*v);
                                        },
                                    ) {{text("mail-compose-attach")}}
                                    AnchoredMenu(
                                        anchor = attach_anchor,
                                        open = attach_open,
                                        placement = Placement::new(Side::Top, Align::Start),
                                    ) {{attach_entries()}}
                                }
                                {self.protection_popover(mail, completion)}
                            }
                            row(class = "mail-compose-action-right") {
                                {self.editor_options(mail, completion)}
                                IconButton(
                                    icon = IconName::Trash,
                                    label = text("mail-compose-discard"),
                                    disabled = Signal::derive_local(move || {
                                        self.sending.get() || self.importing.get().is_some()
                                    }),
                                    on:click = move |_| {
                                        completion.close();
                                        self.confirm.set(Some(Confirm::Discard));
                                    },
                                )
                            }
                        }
                    }
                    {move || {
                        self.show_reference
                            .get()
                            .then(|| self.reference.get())
                            .flatten()
                            .map(|reference| self.reference_pane(reference))
                    }}
                }
                ConfirmDialog(
                    open = confirm_open,
                    size = DialogSize::Sm,
                    title = confirm_title,
                    description = confirm_description,
                    icon = confirm_icon,
                    primary_icon = confirm_primary_icon,
                    confirm_label = confirm_label,
                    cancel_label = Signal::stored_local(text("mail-compose-continue")),
                    destructive = confirm_destructive,
                    on_decision = UnsyncCallback::new(move |decision| {
                        let action = self.confirm.get_untracked();
                        self.confirm.set(None);
                        if decision == DialogDecision::Confirm {
                            match action {
                                Some(Confirm::Send) => self.send(mail, true),
                                Some(Confirm::Discard) => self.discard(),
                                None => {}
                            }
                        }
                    }),
                )
                box {
                    {rich.dialogs()}
                    {snippets.dialog()}
                    {spelling.dialog()}
                    {self.cloud.dialog(self, mail)}
                }
            }
        })
    }

    fn reference_pane(self, reference: ReferenceMessage) -> AnyView {
        let sent_at = reference.sent_at;
        AnyView::new(view! {
            column(class = "mail-compose-reference-pane") {
                row(class = "mail-compose-reference-header") {
                    text(class = "mail-compose-reference-title") {{text("mail-compose-reference-title")}}
                    IconButton(
                        icon = IconName::X,
                        size = ButtonSize::IconSm,
                        label = text("mail-close"),
                        on:click = move |_| self.show_reference.set(false),
                    )
                }
                column(class = "mail-compose-reference-meta") {
                    text(class = "mail-compose-reference-subject") {{reference.subject}}
                    text(class = "mail-compose-hint") {{reference.sender}}
                    {(!reference.recipients.is_empty()).then(|| view! {
                        text(class = "mail-compose-hint") {{reference.recipients}}
                    })}
                    {sent_at.map(|ts| view! {
                        box(class = "mail-compose-hint") {
                            {Timestamp::new(Some(ts))}
                        }
                    })}
                }
                scroll(class = "mail-compose-reference-body") {
                    text(class = "mail-compose-reference-text") {{reference.body}}
                }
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
