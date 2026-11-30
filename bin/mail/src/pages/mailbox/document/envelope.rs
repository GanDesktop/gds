//! Compact message identity with expandable delivery information.
use crate::entities::message::Message;
use gds::{
    i18n::text_untracked as text,
    ui::{IconButtonProps, IconName, IconProps, button::ButtonSize, time::Timestamp},
};
use zgui::prelude::*;

pub(super) fn view(
    display: crate::features::workspace::display::Preferences,
    message: &Message,
    verification: Signal<String, LocalStorage>,
) -> AnyView {
    let sender = if message.sender_label.is_empty() {
        text("mail-unknown-sender")
    } else {
        message.sender_label.clone()
    };
    let address = message
        .sender_address
        .clone()
        .filter(|value| value != &sender);
    let recipients = (!message.to.is_empty()).then(|| message.to.clone());
    let reply_to = (!message.reply_to.is_empty() && message.from != message.reply_to)
        .then(|| gds::t_untracked!("mail-header-reply-to", address = message.reply_to.as_str()));
    let date = message.sent_at;
    let from = message.from.clone();
    let prominent = !message.identity.concerns.is_empty() || message.has_receiver_signature;
    let expanded = RwSignal::new(false);
    AnyView::new(view! {
        column(class = "mail-envelope", class:mail-envelope-expanded=move || expanded.get()) {
            row(class = "mail-envelope-top") {
                box(class="mail-author-mark",a11y:hidden=true) {
                    Icon(name=IconName::User,size=18.)
                }
                column(class="mail-author-line") {
                    row(class="mail-author-identity") {
                        text(class="mail-sender") {{sender}}
                        {address.map(|value| view! { text(class="mail-address mail-author-address") {{value}} })}
                    }
                    {recipients.clone().map(|value| view! {
                        text(class="mail-recipient-preview") {{gds::t!("mail-reader-recipient",recipient=value.clone())}}
                    })}
                }
                row(class="mail-envelope-meta") {
                    {date.map(|value| view! {box(class="mail-date") {{Timestamp::new(Some(value))}}})}
                    IconButton(size=ButtonSize::IconSm,
                        icon=Signal::derive_local(move||if expanded.get(){IconName::ChevronUp}else{IconName::ChevronDown}),
                        label=text("mail-envelope-details"),a11y:expanded=move || expanded.get(),
                        active=Signal::derive_local(move||expanded.get()),
                        on:click=move |_|expanded.update(|show| *show = !*show))
                }
            }
            {reply_to.map(|value| view! {text(class="mail-address mail-reply-address") {{value}}})}
            {prominent.then(|| view! {row(class="mail-sender-proof"){
                Icon(name=IconName::Shield,size=14.) text(class="mail-status") {{move||verification.get()}}
            }})}
            column(class="mail-envelope-details",class:mail-hidden=move||!expanded.get()){
                {(!from.is_empty()).then(||view!{row(class="mail-envelope-row"){
                    text(class="mail-envelope-label") {{text("mail-from")}}
                    text(class="mail-envelope-value") {{from}}
                }})}
                {recipients.map(|value| view! {row(class = "mail-envelope-row") {
                    text(class = "mail-envelope-label") {{text("mail-to")}}
                    text(class = "mail-envelope-value") {{value}}
                }})}
                {date.map(|value| view! {row(class = "mail-envelope-row") {
                    text(class = "mail-envelope-label") {{text("mail-column-date")}}
                    text(class = "mail-date mail-full-date") {{move ||display.precise(value)}}
                }})}
                {(!prominent).then(||view!{row(class="mail-sender-proof"){
                    Icon(name=IconName::Shield,size=14.) text(class="mail-status") {{move||verification.get()}}
                }})}
            }
        }
    })
}
