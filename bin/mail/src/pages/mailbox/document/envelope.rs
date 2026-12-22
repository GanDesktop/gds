//! Compact message identity with expandable delivery information, Cc parsing, star toggle,
//! and clickable sender verification badge.
use super::super::Mailbox;
use crate::entities::message::Message;
use gds::{
    i18n::text_untracked as text,
    ui::{
        AvatarProps, AvatarSize, BannerTone, DescriptionListProps, DescriptionRowProps,
        DescriptionSize, IconButtonProps, IconName, IconProps, InlineBannerProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        time::Timestamp,
    },
};
use mailparse::MailHeaderMap;
use zgui::prelude::*;

fn header_cc(message: &Message) -> Option<String> {
    let (headers, _) = mailparse::parse_headers(message.headers()).ok()?;
    let cc = headers.get_first_value("Cc")?;
    let trimmed = cc.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(super) fn view(
    mail: Mailbox,
    display: crate::features::workspace::display::Preferences,
    message: &Message,
    verification: Signal<String, LocalStorage>,
    on_open_privacy: impl Fn() + Clone + 'static,
) -> AnyView {
    let sender = if message.sender_label.is_empty() {
        text("mail-unknown-sender")
    } else {
        message.sender_label.clone()
    };
    let initial = sender
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned());
    let address = message
        .sender_address
        .clone()
        .filter(|value| value != &sender);
    let recipients = (!message.to.is_empty()).then(|| message.to.clone());
    let cc = header_cc(message);
    let reply_to = (!message.reply_to.is_empty() && message.from != message.reply_to)
        .then(|| gds::t_untracked!("mail-header-reply-to", address = message.reply_to.as_str()));
    let date = message.sent_at;
    let from = message.from.clone();
    let has_remote = message.remote_id.is_some();
    let starred = Signal::derive_local(move || {
        mail.reader.messages.with(|ms| {
            ms.get(mail.reader.selected.get())
                .is_some_and(|m| m.flags.iter().any(|f| f.eq_ignore_ascii_case(r"\Flagged")))
        })
    });
    let has_concerns = !message.identity.concerns.is_empty();
    let prominent = has_concerns || message.has_receiver_signature;
    let expanded = RwSignal::new(false);
    let open_privacy_top = on_open_privacy.clone();
    let open_privacy_banner = on_open_privacy.clone();
    let open_privacy_details = on_open_privacy;
    let recipient_line = match (&recipients, &cc) {
        (Some(to), Some(cc_val)) => Some(format!(
            "{} · {} {}",
            gds::t_untracked!("mail-reader-recipient", recipient = to.as_str()),
            text("mail-reader-cc"),
            cc_val
        )),
        (Some(to), None) => Some(gds::t_untracked!(
            "mail-reader-recipient",
            recipient = to.as_str()
        )),
        (None, Some(cc_val)) => Some(format!("{} {cc_val}", text("mail-reader-cc"))),
        (None, None) => None,
    };

    AnyView::new(view! {
        column(class = "mail-envelope", class:mail-envelope-expanded = move || expanded.get()) {
            row(class = "mail-envelope-top") {
                Avatar(
                    size = AvatarSize::Md,
                    fallback = initial,
                    a11y:hidden = true,
                )
                column(class = "mail-author-line") {
                    row(class = "mail-author-identity") {
                        text(class = "mail-sender") {{sender}}
                        {address.map(|value| view! {
                            text(class = "mail-address mail-author-address") {{value}}
                        })}
                        {(!has_concerns && message.has_receiver_signature).then(|| view! {
                            Button(
                                size = ButtonSize::Xs,
                                variant = ButtonVariant::Ghost,
                                class = "mail-sender-proof-trigger",
                                icon = IconName::ShieldCheck,
                                on:click = move |_| open_privacy_top(),
                            ) {{move || verification.get()}}
                        }.into_view())}
                    }
                    {recipient_line.map(|line| view! {
                        text(class = "mail-recipient-preview") {{line}}
                    })}
                }
                row(class = "mail-envelope-meta") {
                    {has_remote.then(|| view! {
                        IconButton(
                            size = ButtonSize::IconSm,
                            class = "mail-star-button",
                            class:mail-star-active = move || starred.get(),
                            icon = IconName::Star,
                            active = starred,
                            label = Signal::derive_local(move || {
                                text(if starred.get() { "mail-org-unstar" } else { "mail-org-star" })
                            }),
                            on:click = move |_| mail.organize.quick_star(mail, true, !starred.get_untracked()),
                        )
                    }.into_view())}
                    box(class = "mail-date") {{Timestamp::new(date)}}
                    Button(
                        size = ButtonSize::IconSm,
                        variant = ButtonVariant::Ghost,
                        tooltip = text("mail-envelope-details"),
                        a11y:label = text("mail-envelope-details"),
                        a11y:expanded = move || expanded.get(),
                        active = Signal::derive_local(move || expanded.get()),
                        on:click = move |_| expanded.update(|show| *show = !*show),
                    ) {
                        box(
                            class = "mail-chevron-rot",
                            attr:data-open = move || expanded.get().then(|| String::from("true")),
                        ) {
                            Icon(name = IconName::ChevronDown, size = 14.0)
                        }
                    }
                }
            }
            {has_concerns.then(|| AnyView::new(view! {
                box(class = "mail-envelope-warning") {
                    {move || {
                        let open_privacy = open_privacy_banner.clone();
                        let summary = verification.get();
                        AnyView::new(view! {
                            InlineBanner(
                                tone = BannerTone::Warning,
                                compact = true,
                                summary = summary,
                                actions = AnyView::new(view! {
                                    Button(
                                        size = ButtonSize::Xs,
                                        variant = ButtonVariant::Outline,
                                        on:click = move |_| open_privacy(),
                                    ) {{text("mail-image-privacy")}}
                                }),
                            )
                        })
                    }}
                }
            }))}
            {reply_to.map(|value| view! { text(class = "mail-address mail-reply-address") {{value}} })}
            column(class = "mail-envelope-details", class:mail-hidden = move || !expanded.get()) {
                DescriptionList(size = DescriptionSize::Sm) {
                    {(!from.is_empty()).then(|| view! {
                        DescriptionRow(label = text("mail-from")) {
                            text(class = "mail-envelope-value") {{from}}
                        }
                    }.into_view())}
                    {recipients.map(|value| view! {
                        DescriptionRow(label = text("mail-to")) {
                            text(class = "mail-envelope-value") {{value}}
                        }
                    }.into_view())}
                    {cc.map(|value| view! {
                        DescriptionRow(label = text("mail-reader-cc")) {
                            text(class = "mail-envelope-value") {{value}}
                        }
                    }.into_view())}
                    {date.map(|value| view! {
                        DescriptionRow(label = text("mail-column-date")) {
                            text(class = "mail-date mail-full-date") {{move || display.precise(value)}}
                        }
                    }.into_view())}
                }
                {(!prominent).then(|| view! {
                    row(class = "mail-sender-proof") {
                        Icon(name = IconName::Shield, size = 14.)
                        Button(
                            size = ButtonSize::Xs,
                            variant = ButtonVariant::Ghost,
                            on:click = move |_| open_privacy_details(),
                        ) {{move || verification.get()}}
                    }
                }.into_view())}
            }
        }
    })
}
