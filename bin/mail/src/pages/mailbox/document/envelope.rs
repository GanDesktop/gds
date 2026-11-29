//! Compact message identity with expandable delivery information.
use crate::entities::message::Message;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        time::{Format, Timestamp},
    },
};
use zgui::prelude::*;

pub(super) fn view(message: &Message) -> AnyView {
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
    let has_details = recipients.is_some() || reply_to.is_some() || date.is_some();
    let expanded = RwSignal::new(false);
    AnyView::new(view! {
        column(class = "mail-envelope") {
            row(class = "mail-envelope-top") {
                column(class = "mail-author-line") {
                    text(class = "mail-sender") {{sender}}
                    {address.map(|value| view! { text(class = "mail-address") {{value}} })}
                }
                {date.map(|value| view! {box(class = "mail-date") {{Timestamp::new(Some(value))}}})}
                {has_details.then(|| view! {
                    Button(variant = ButtonVariant::Ghost, size = ButtonSize::Sm,
                        toggled = Signal::derive_local(move || expanded.get()), a11y:expanded = move || expanded.get(),
                        on:click = move |_| expanded.update(|show| *show = !*show)) {
                        {move || view! { Icon(name = if expanded.get() { IconName::ChevronUp } else { IconName::ChevronDown }, size = 14.) }.into_view()}
                        {text("mail-envelope-details")}
                    }
                }.into_view())}
            }
            column(class = "mail-envelope-details", class:mail-hidden = move || !expanded.get()) {
                {recipients.map(|value| view! {row(class = "mail-envelope-row") {
                    text(class = "mail-envelope-label") {{text("mail-to")}}
                    text(class = "mail-envelope-value") {{value}}
                }})}
                {reply_to.map(|value| view! {text(class = "mail-address") {{value}}})}
                {date.map(|value| view! {row(class = "mail-envelope-row") {
                    text(class = "mail-envelope-label") {{text("mail-column-date")}}
                    box(class = "mail-date") {{Timestamp::new(Some(value)).format(Format::Absolute)}}
                }})}
            }
        }
    })
}
