use super::Mailbox;
use crate::{
    entities::{
        mailing_list::{Command, List},
        message::Message,
    },
    features::mailing_list::{self, VerifiedEndpoint},
};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
        spinner::SpinnerProps,
    },
};
use std::sync::Arc;
use url::Url;
use zgui::prelude::*;

#[derive(Clone)]
enum Method {
    Manual(Command, Url),
    OneClick(VerifiedEndpoint),
}
impl Method {
    fn label(&self) -> &'static str {
        match self {
            Self::Manual(Command::Subscribe, u) if u.scheme() == "mailto" => "mail-list-join-email",
            Self::Manual(Command::Unsubscribe, u) if u.scheme() == "mailto" => {
                "mail-list-leave-email"
            }
            Self::Manual(Command::Subscribe, _) => "mail-list-join-web",
            Self::Manual(Command::Unsubscribe, _) => "mail-list-leave-web",
            Self::OneClick(_) => "mail-list-leave-post",
        }
    }
    fn target(&self) -> &Url {
        match self {
            Self::Manual(_, u) => u,
            Self::OneClick(e) => e.url(),
        }
    }
    fn summary(&self) -> String {
        endpoint_summary(self.target())
    }
}

fn endpoint_summary(url: &Url) -> String {
    if url.scheme().eq_ignore_ascii_case("mailto") {
        url.path().to_owned()
    } else if let Some(host) = url.host_str() {
        match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        }
    } else {
        url.scheme().to_owned()
    }
}
#[derive(Clone)]
enum Proof {
    Unchecked,
    Checking,
    Unavailable,
    Valid(VerifiedEndpoint),
    Submitted,
}
#[derive(Clone)]
enum Stage {
    Options,
    Review(Method),
    Posting,
    Outcome(String),
}
#[derive(Clone, Copy)]
struct Sheet {
    list: StoredValue<List, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
    stage: RwSignal<Stage, LocalStorage>,
    proof: RwSignal<Proof, LocalStorage>,
}

pub(super) fn view(mail: Mailbox, message: &Message) -> Option<AnyView> {
    let list = message.mailing_list.as_ref()?;
    let id = list.id.clone();
    let tools = !list.subscribe.is_empty() || !list.unsubscribe.is_empty();
    let sheet = Sheet {
        list: StoredValue::new_local(list.clone()),
        open: RwSignal::new_local(false),
        stage: RwSignal::new_local(Stage::Options),
        proof: RwSignal::new_local(Proof::Unchecked),
    };
    let visible = zgui_ui_primitives::Binding::controlled(
        Signal::derive_local(move || sheet.open.get()),
        move |value: bool| {
            sheet.open.set(value);
            if !value && matches!(sheet.stage.get_untracked(), Stage::Review(_)) {
                sheet.stage.set(Stage::Options);
            }
        },
    );
    let raw = Arc::clone(&message.raw);
    Some(AnyView::new(
        view! {row(class="mail-envelope-row mail-list-management"){
            text(class="mail-envelope-label"){{text("mail-list-mailing-list")}}
            {id.map(|id|view!{text(class="mail-list-identifier"){{id}}})}
            {tools.then(||view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::List,
                on:click=move |_|sheet.show(mail,Arc::clone(&raw))){{text("mail-list-options")}}}.into_view())}
            ModalDialog(open=visible,size=DialogSize::Md){
                column(class="mail-list-sheet"){
                    DialogTitle {{text("mail-list-options")}}
                    {move||sheet.list.with_value(|l|l.id.clone()).map(|id|view!{text(class="mail-list-identifier"){{id}}})}
                    {move||sheet.content(mail)}
                }
            }
        }},
    ))
}

impl Sheet {
    fn show(self, mail: Mailbox, raw: Arc<[u8]>) {
        self.open.set(true);
        if !mail.offline.get_untracked()
            && self.list.with_value(|l| l.one_click_candidate().is_some())
            && matches!(
                self.proof.get_untracked(),
                Proof::Unchecked | Proof::Unavailable
            )
        {
            self.proof.set(Proof::Checking);
            mail.tasks.run_blocking(
                "Verify mailing-list DKIM signature",
                move || mailing_list::verify(&raw),
                move |result| {
                    self.proof.try_update(|p| {
                        *p = match result {
                            Ok(Some(endpoint)) => Proof::Valid(endpoint),
                            _ => Proof::Unavailable,
                        }
                    });
                },
            );
        }
    }
    fn option(self, method: Method) -> AnyView {
        let label = text(method.label());
        let summary = method.summary();
        AnyView::new(view! {row(class="mail-list-method"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.stage.set(Stage::Review(method.clone()))){{label}}
            text(class="mail-list-endpoint"){{summary}}
        }})
    }
    fn content(self, mail: Mailbox) -> AnyView {
        match self.stage.get() {
            Stage::Options => {
                let mut rows = Vec::new();
                let offered = self.list.with_value(|l| l.one_click_candidate().is_some());
                if offered {
                    match (mail.offline.get(), self.proof.get()) {
                        (true, _) => {
                            rows.push(AnyView::new(view! {text{{text("mail-list-offline")}}}))
                        }
                        (_, Proof::Valid(e)) => rows.push(self.option(Method::OneClick(e))),
                        (_, Proof::Checking) => {
                            rows.push(AnyView::new(view! {text{{text("mail-list-checking")}}}))
                        }
                        (_, Proof::Unavailable) => {
                            rows.push(AnyView::new(view! {text{{text("mail-list-unverified")}}}))
                        }
                        (_, Proof::Unchecked | Proof::Submitted) => {}
                    }
                }
                self.list.with_value(|list| {
                    for (command, urls) in [
                        (Command::Unsubscribe, &list.unsubscribe),
                        (Command::Subscribe, &list.subscribe),
                    ] {
                        rows.extend(
                            urls.iter()
                                .map(|u| self.option(Method::Manual(command, u.clone()))),
                        );
                    }
                });
                AnyView::new(
                    view! {scroll(class="mail-list-methods"){column(class="mail-list-method-list"){{rows}}}},
                )
            }
            Stage::Review(method) => {
                let one_click = matches!(&method, Method::OneClick(_));
                let email = method.target().scheme() == "mailto";
                let summary = method.summary();
                let full_url = method.target().to_string();
                let show_full = RwSignal::new_local(false);
                let label = text(method.label());
                let confirm = text(if one_click {
                    "mail-list-confirm-post"
                } else if email {
                    "mail-list-open-draft"
                } else {
                    "mail-list-open-site"
                });
                AnyView::new(view! {column(class="mail-list-sheet"){
                    text(class="mail-list-action-title"){{label}}
                    text(class="mail-list-endpoint"){{summary}}
                    text{{text(if one_click {"mail-list-post-detail"}else if email{"mail-list-email-detail"}else{"mail-list-web-detail"})}}
                    Button(
                        class = "mail-list-detail-toggle",
                        size = ButtonSize::Xs,
                        variant = ButtonVariant::Ghost,
                        on:click = move |_| show_full.update(|v| *v = !*v),
                    ) {{move || text(if show_full.get() { "mail-list-hide-link" } else { "mail-list-show-link" })}}
                    {move || show_full.get().then(|| {
                        let url = full_url.clone();
                        view! {
                            scroll(class = "mail-list-full-url") {
                                text {{url}}
                            }
                        }.into_view()
                    })}
                    row(class="mail-list-confirm"){
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.stage.set(Stage::Options)){{text("mail-file-cancel")}}
                        Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||one_click && mail.offline.get()),
                            on:click=move |_|self.confirm(mail)){{confirm}}
                    }
                }})
            }
            Stage::Posting => AnyView::new(view! {
                column(class = "mail-list-sheet") {
                    row(class = "mail-org-controls") {
                        Spinner(size = 14.0)
                        text(a11y:role = zgui::vocab::Role::Status) {{text("mail-list-posting")}}
                    }
                    row(class = "mail-list-confirm") {
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Ghost,
                            on:click = move |_| self.open.set(false),
                        ) {{text("mail-close")}}
                    }
                }
            }),
            Stage::Outcome(message) => AnyView::new(view! {column(class="mail-list-sheet"){
                text(a11y:role=zgui::vocab::Role::Status){{message}}
                row(class="mail-list-confirm"){
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.stage.set(Stage::Options)){{text("mail-list-other-methods")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.open.set(false)){{text("mail-close")}}
                }
            }}),
        }
    }
    fn confirm(self, mail: Mailbox) {
        let Stage::Review(method) = self.stage.get_untracked() else {
            return;
        };
        match method {
            Method::Manual(_, url) => {
                self.open.set(false);
                self.stage.set(Stage::Options);
                mail.follow_link(url);
            }
            Method::OneClick(endpoint) => {
                if mail.offline.get_untracked() {
                    return;
                }
                self.proof.set(Proof::Submitted);
                self.stage.set(Stage::Posting);
                let account = mail.account.get_value();
                mail.tasks.run_blocking(
                    "Submit confirmed list unsubscribe",
                    move || endpoint.submit(&account.network_route()?),
                    move |result| {
                        let summary = match result {
                            Ok(code) if (200..300).contains(&code) => {
                                gds::t_untracked!("mail-list-accepted", code = code.to_string())
                            }
                            Ok(code) => {
                                gds::t_untracked!("mail-list-rejected", code = code.to_string())
                            }
                            Err(_) => text("mail-list-unknown"),
                        };
                        self.stage.try_update(|s| *s = Stage::Outcome(summary));
                    },
                );
            }
        }
    }
}
