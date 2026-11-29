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
    use crate::features::links::Notice;
    let opening = url::Url::parse(&url).ok();
    let notice = opening.as_ref().and_then(|url| {
        let host = url.host_str()?.to_owned();
        mail.link_notice(url).map(|reason| match reason {
            Notice::DifferentHost(shown) => {
                gds::t_untracked!("mail-link-different-host", shown = shown, host = host)
            }
            Notice::UserInfo => gds::t_untracked!("mail-link-user-info", host = host),
            Notice::InternationalDomain => gds::t_untracked!("mail-link-idn", host = host),
        })
    });
    let copying = url.clone();
    let open = move |_: &mut EventCx<'_, events::Click>| {
        target.set(None);
        if let Some(url) = opening.clone() {
            mail.follow_link(url);
        }
    };
    view! {
        column(class = "mail-link-review") {
            {notice.map(|reason| view! {
                text(class = "mail-link-reason", a11y:role = zgui::vocab::Role::Status) {{reason}}
            })}
            row(class = "mail-target") {
                text(class = "mail-url") {{url}}
                Button(size = ButtonSize::Sm, on:click = open) {{text("mail-open")}}
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                    on:click = move |_| copy(copying.clone(), mail.status)) {{text("mail-copy-link")}}
                Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                    on:click = move |_| target.set(None)) {{text("mail-close")}}
            }
        }
    }
}
