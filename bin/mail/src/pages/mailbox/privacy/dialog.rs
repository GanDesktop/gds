use super::{Details, Privacy, Scope, privacy, text};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::InputFieldProps,
};
use zgui::prelude::*;
impl Privacy {
    fn message(self, d: Details) -> AnyView {
        let from = d.identity.from_fields.join(" | ");
        let reply = if d.identity.replies.is_empty() {
            format!("{} {from}", text("mail-trust-reply-fallback"))
        } else {
            format!("Reply-To: {}", d.identity.replies.join(" | "))
        };
        let origin = if d.hosts.is_empty() {
            text("mail-trust-no-hosts")
        } else {
            d.hosts.join("\n")
        };
        let concerns = Self::concerns(&d.identity);
        let digest = d.digest;
        let received = d.received;
        let from_domain = d.identity.domain.clone();
        let allowed = d.clone();
        let can = Signal::derive_local(move || !self.can_approve(&allowed));
        let sender = d.identity.address.unwrap_or_default();
        let domain = d.identity.domain.unwrap_or_default();
        AnyView::new(view! {column(class="mail-privacy-section"){
            text(class="mail-privacy-value") {{format!("From: {from}")}}
            text(class="mail-privacy-value") {{reply}}
            {concerns.map(|c| AnyView::new(view!{text(class="mail-status") {{c}}}))}
            text(class="mail-status") {{move||self.status(digest,received,from_domain.as_deref())}}
            text(class="mail-list-subject") {{text("mail-trust-hosts")}}
            text(class="mail-privacy-value") {{origin}}
            text(class="mail-status") {{text("mail-trust-domain-proof")}}
            row(class="mail-source-tools"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=can,on:click=move |_|self.approve(Scope::Address)) {{format!("{} {sender}",text("mail-trust-allow-address"))}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=can,on:click=move |_|self.approve(Scope::Domain)) {{format!("{} {domain}",text("mail-trust-allow-domain"))}}
            }
        }})
    }
    pub(in crate::pages::mailbox) fn dialog(self, mail: super::Mailbox) -> AnyView {
        let account = self.account.with_value(Option::is_some);
        AnyView::new(view! {
            ModalDialog(open=self.open,size=DialogSize::Lg){
                column(class="mail-privacy-panel"){
                    DialogTitle {{text("mail-image-privacy")}}
                    text(class="mail-list-subject") {{self.label.get_value()}}
                    {move||self.details.get().map(|d|self.message(d))}
                    text(class="mail-list-subject") {{text("mail-trust-rules")}}
                    {move|| {
                        let rules=self.policy.with(|p|p.rules.clone());
                        if rules.is_empty(){return AnyView::new(view!{text(class="mail-status") {{text("mail-trust-no-rules")}}});}
                        let rows=rules.into_iter().map(|(scope,v)|{
                            let label=format!("{} · {v}",text(if scope==Scope::Address{"mail-trust-address"}else{"mail-trust-domain"}));
                            AnyView::new(view!{row(class="mail-source-tools"){text(class="mail-privacy-value") {{label}}
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.update(|a|privacy::store()?.rule(a,scope,&v,false))) {{text("mail-trust-revoke")}}
                            }})
                        }).collect::<Vec<_>>();
                        AnyView::new(view!{column {{rows}}})
                    }}
                    {account.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.editing.update(|b|*b = !*b)) {{text("mail-trust-boundary")}}}))}
                    for _edit in move||self.editing.get().then_some(()),key=|_:&()|(){
                        column(class="mail-privacy-section"){
                            text(class="mail-status") {{text("mail-trust-pin-help")}}
                            InputField(compact=true,value=self.service,label=text("mail-trust-service"),placeholder=text("mail-trust-service"))
                            InputField(compact=true,value=self.selector,label=text("mail-trust-selector"),placeholder=text("mail-trust-selector"))
                            InputField(compact=true,value=self.key,label=text("mail-trust-key"),placeholder=text("mail-trust-key"))
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_| self.save(mail)) {{text("mail-trust-save")}}
                        }
                    }
                    {(!account).then(||AnyView::new(view!{text(class="mail-status") {{text("mail-trust-no-account")}}}))}
                    text(class="mail-status") {{move||self.notice.get()}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_| self.open.set(false)) {{text("mail-close")}}
                }
            }
        })
    }
}
