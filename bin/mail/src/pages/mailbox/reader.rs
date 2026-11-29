use super::Mailbox;
pub(super) use crate::shared::clipboard::copy;
pub(super) use crate::widgets::message_body::{plain, simplified};
use gds::{
    i18n::text_untracked as text,
    ui::button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::prelude::*;
pub(super) type LinkTarget = RwSignal<Option<String>>;

pub(super) fn link_bar(mail: Mailbox, target: LinkTarget, url: String) -> impl IntoView {
    let opening = url.clone();
    let copying = url.clone();
    view! {
        row(class = "mail-target") {
            text(class = "mail-url") {{url}}
            Button(size = ButtonSize::Sm, on:click = move |_| {target.set(None); mail.open_link(&opening)}) {
                {text("mail-open")}
            }
            Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                on:click = move |_| copy(copying.clone(), mail.status)) {{text("mail-copy-link")}}
            Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                on:click = move |_| target.set(None)) {{text("mail-close")}}
        }
    }
}
