use super::*;
use crate::entities::accounts::ews::Ews;

#[derive(Clone, Copy)]
pub(super) struct Fields {
    url: RwSignal<String>,
    mailbox: RwSignal<String>,
    write: RwSignal<bool>,
    send: RwSignal<bool>,
}
impl Fields {
    pub(super) fn configured(self) -> bool {
        self.url.with(|v| !v.trim().is_empty())
    }
    pub(super) fn new(prior: Option<&Ews>) -> Self {
        Self {
            url: RwSignal::new(prior.map(|e| e.url.clone()).unwrap_or_default()),
            mailbox: RwSignal::new(prior.and_then(|e| e.mailbox.clone()).unwrap_or_default()),
            write: RwSignal::new(prior.is_some_and(|e| e.write)),
            send: RwSignal::new(prior.is_some_and(|e| e.send)),
        }
    }
    pub(super) fn settings(self, form: Form) -> Option<Ews> {
        let url = self.url.get_untracked().trim().to_owned();
        (!url.is_empty()).then(|| Ews {
            url,
            user: form.imap.user.get_untracked().trim().into(),
            mailbox: Some(self.mailbox.get_untracked().trim().to_owned()).filter(|s| !s.is_empty()),
            write: self.write.get_untracked(),
            send: self.send.get_untracked(),
        })
    }
    pub(super) fn view(self, form: Form, page: Page) -> AnyView {
        let busy = Signal::derive_local(move || page.busy.get());
        AnyView::new(view! {column(class="mail-account-section-box"){
            text(class="mail-account-secondary"){{text("mail-ews-hint")}}
            {field("mail-ews-url",self.url,false)}
            {field("mail-account-username",form.imap.user,false)}
            {field("mail-account-password",form.imap.password,true)}
            {field("mail-ews-mailbox",self.mailbox,false)}
            row(class="mail-accounts-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.write.update(|v| *v = !*v)){{move||text(if self.write.get(){"mail-graph-write-on"}else{"mail-graph-write-off"})}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.send.update(|v| *v = !*v)){{move||text(if self.send.get(){"mail-ews-send-on"}else{"mail-graph-send-off"})}}
            }
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|form.request(page,Use::Test(Protocol::Imap))){{text("mail-ews-check")}}
            {form.previous.get_value().filter(|p|p.settings.ews.is_some()).map(|p|{
                let saved=StoredValue::new_local(Account::Saved(Arc::new(p)));
                AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|{
                    let account=saved.get_value();
                    page.task("Check saved EWS mailbox rights",move||crate::features::transport::ews::session(&account),move|caps|{
                        let write=text(if caps["write"]==true{"mail-graph-write-on"}else{"mail-graph-write-off"});
                        let send=text(if caps["sendRequested"]==true{"mail-ews-send-on"}else{"mail-graph-send-off"});
                        page.notice.set(format!("{} · {} · {write} · {send}",caps["mailbox"].as_str().unwrap_or_default(),text("mail-graph-read")));
                    });
                }){{text("mail-graph-check")}}})
            })}
        }})
    }
}
