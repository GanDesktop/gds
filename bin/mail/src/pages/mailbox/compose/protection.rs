use super::*;
use crate::entities::protection::{Protection, Scheme};
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
const CHOICES: [(&str, Scheme, bool, bool); 7] = [
    ("mail-crypto-none", Scheme::OpenPgp, false, false),
    ("mail-crypto-p-sign", Scheme::OpenPgp, true, false),
    ("mail-crypto-p-encrypt", Scheme::OpenPgp, false, true),
    ("mail-crypto-p-both", Scheme::OpenPgp, true, true),
    ("mail-crypto-s-sign", Scheme::Smime, true, false),
    ("mail-crypto-s-encrypt", Scheme::Smime, false, true),
    ("mail-crypto-s-both", Scheme::Smime, true, true),
];
impl Draft {
    pub(super) fn protection_choice(self) -> &'static str {
        let p = self.form.protection.get();
        CHOICES
            .iter()
            .find(|(_, scheme, s, e)| (*scheme, *s, *e) == (p.scheme, p.sign, p.encrypt))
            .map_or(CHOICES[0].0, |choice| choice.0)
    }

    pub(super) fn protection_row(self, mail: Mailbox) -> AnyView {
        let mode = Binding::controlled(
            Signal::derive_local(move || self.protection_choice().to_owned()),
            move |key: String| {
                if let Some(&(_, scheme, sign, encrypt)) = CHOICES.iter().find(|a| a.0 == key) {
                    self.form.protection.set(Protection {
                        scheme,
                        sign,
                        encrypt,
                    });
                    self.edited();
                }
            },
        );
        AnyView::new(
            view! {row(class="mail-protection-options", a11y:role=Role::Group, a11y:label=text("mail-crypto-title")){
                text(class="mail-calendar-caption"){{text("mail-crypto-title")}}
                Select(value=mode){SelectTrigger(label=text("mail-crypto-title"),class="mail-identity-trigger"){SelectValue()}
                    SelectContent{{CHOICES.iter().map(|(key,_,_,_)|{let label=text(key);AnyView::new(view!{SelectItem(value=*key,text=label.clone()){{label}}})}).collect::<Vec<_>>()}}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move|_|match self.form.protection.get_untracked().scheme{Scheme::OpenPgp=>super::super::openpgp::show(mail),Scheme::Smime=>super::super::smime::show(mail)}){{move||text(if self.form.protection.get().scheme==Scheme::Smime{"mail-crypto-certs"}else{"mail-crypto-keys"})}}
                {move||self.form.protection.get().enabled().then(||view!{text(class="mail-calendar-caption"){{text("mail-crypto-local-draft")}}})}
            }},
        )
    }
}
