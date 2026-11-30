//! Offline reference and direct recovery actions for the current mail workspace.
use super::Mailbox;
use crate::entities::diagnostics::{Check, Event, Outcome};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps},
        help::{HelpPageProps, ShortcutHeadingProps},
    },
};
use zgui::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Topic {
    Accounts,
    Offline,
    Privacy,
    Backup,
    Auth,
    Smtp,
    Tls,
    Qq,
    Netease,
    Gmail,
    Microsoft,
}
use Topic::{Accounts, Auth, Backup, Gmail, Microsoft, Netease, Offline, Privacy, Qq, Smtp, Tls};

const GROUPS: &[(&str, &[Topic])] = &[
    (
        "mail-guide-getting-started",
        &[Accounts, Offline, Privacy, Backup],
    ),
    ("mail-guide-problems", &[Auth, Smtp, Tls]),
    ("mail-guide-providers", &[Qq, Netease, Gmail, Microsoft]),
];

impl Topic {
    fn id(self) -> &'static str {
        match self {
            Accounts => "account",
            Offline => "offline",
            Privacy => "privacy",
            Backup => "backup",
            Auth => "auth",
            Smtp => "smtp",
            Tls => "tls",
            Qq => "qq",
            Netease => "netease",
            Gmail => "gmail",
            Microsoft => "microsoft",
        }
    }
    fn label(self, field: &str) -> String {
        text(&format!("mail-guide-{}-{field}", self.id()))
    }
    fn sources(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Qq => &[(
                "mail-guide-qq-source",
                "https://service.mail.qq.com/detail/0/75",
            )],
            Netease => &[(
                "mail-guide-netease-source",
                "https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac217accc876718fdc1",
            )],
            Gmail => &[
                (
                    "mail-guide-gmail-source",
                    "https://support.google.com/mail/answer/7126229",
                ),
                (
                    "mail-guide-google-passwords",
                    "https://support.google.com/accounts/answer/185833",
                ),
            ],
            Microsoft => &[
                (
                    "mail-guide-outlook-source",
                    "https://support.microsoft.com/en-us/outlook/pop-imap-and-smtp-settings-for-outlook-com",
                ),
                (
                    "mail-guide-exchange-source",
                    "https://learn.microsoft.com/en-us/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission",
                ),
            ],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Guide {
    open: RwSignal<bool, LocalStorage>,
    topic: RwSignal<Option<Topic>, LocalStorage>,
}

fn diagnosis(checks: &[Event]) -> Option<Topic> {
    if checks
        .iter()
        .any(|e| e.outcome == Outcome::SmtpAuthDisabled)
    {
        return Some(Smtp);
    }
    if checks.iter().any(|e| e.outcome == Outcome::Tls) {
        return Some(Tls);
    }
    let incoming_ok = checks
        .iter()
        .any(|e| e.check == Check::Imap && e.outcome == Outcome::Ok);
    if incoming_ok
        && checks.iter().any(|e| {
            e.check == Check::Smtp
                && matches!(
                    e.outcome,
                    Outcome::Server | Outcome::Authentication | Outcome::Unsupported
                )
        })
    {
        return Some(Smtp);
    }
    checks
        .iter()
        .any(|e| e.outcome == Outcome::Authentication)
        .then_some(Auth)
}

impl Guide {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            topic: RwSignal::new_local(None),
        }
    }
    pub(super) fn show(self, topic: Option<Topic>) {
        self.topic.set(topic);
        self.open.set(true);
    }
    pub(super) fn troubleshoot(self, checks: &[Event]) {
        self.show(diagnosis(checks));
    }
    fn index(self) -> AnyView {
        let groups = GROUPS.iter().map(|&(heading,topics)| {
            let buttons = topics.iter().map(|&topic| AnyView::new(view! {
                Button(variant=ButtonVariant::Outline,size=ButtonSize::Sm,on:click=move |_|self.topic.set(Some(topic))) {{topic.label("title")}}
            })).collect::<Vec<_>>();
            AnyView::new(view! {column(class="mail-guide-group") {
                ShortcutHeading {{text(heading)}}
                row(class="mail-guide-options") {{buttons}}
            }})
        }).collect::<Vec<_>>();
        AnyView::new(view! {column(class="mail-guide-index") {{groups}}})
    }
    fn action(self, mail: Mailbox, label: &'static str, activate: fn(Mailbox)) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                self.open.set(false);
                activate(mail);
            }) {{text(label)}}},
        )
    }
    fn article(self, mail: Mailbox, topic: Topic) -> AnyView {
        let mut actions = Vec::new();
        match topic {
            Accounts | Auth | Smtp | Tls | Qq | Netease | Gmail | Microsoft => {
                actions.push(self.action(mail, "mail-accounts-title", |m| m.profiles.show(false)));
                actions.push(self.action(mail, "mail-diag-title", |m| m.diagnostics.show(m)));
            }
            Offline => {
                if mail.account.with_value(|a| a.has_incoming()) {
                    actions.push(self.action(mail, "mail-download-title", |m| m.downloads.show(m)));
                }
                actions.push(self.action(mail, "mail-sync-tasks", |m| m.sync.show()));
            }
            Privacy => {
                actions
                    .push(self.action(mail, "mail-image-privacy", |m| m.privacy.show_settings()));
                actions.push(self.action(mail, "mail-diag-title", |m| m.diagnostics.show(m)));
            }
            Backup => actions.push(self.action(mail, "mail-local-title", |m| m.archive.show(m))),
        }
        let sources=topic.sources().iter().map(|&(label,url)|AnyView::new(view!{
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::ExternalLink,on:click=move |_|{
                if let Ok(url)=url::Url::parse(url) { Gds::current().ui().open_url(url); }
            }) {{text(label)}}
        })).collect::<Vec<_>>();
        AnyView::new(view! {column(class="mail-guide-article") {
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::ArrowLeft,on:click=move |_|self.topic.set(None)) {{text("mail-guide-topics")}}
            ShortcutHeading {{topic.label("title")}}
            text(class="mail-guide-paragraph") {{topic.label("body")}}
            text(class="mail-guide-paragraph") {{topic.label("next")}}
            row(class="mail-guide-options") {{actions}}
            {(!sources.is_empty()).then(|| AnyView::new(view! {row(class="mail-guide-options") {{sources}}}))}
        }})
    }
    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        zgui::view::install_stylesheet("gds-mail-guide", include_str!("guide.css"));
        AnyView::new(
            view! {ModalDialog(open=self.open,size=DialogSize::Lg,class="mail-guide-dialog") {
                DialogHeader {DialogTitle {{text("mail-guide-title")}}}
                HelpPage(class="mail-guide-page") {
                    {move||self.topic.get().map_or_else(||self.index(),|t|self.article(mail,t))}
                }
            }},
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gds::i18n::Language;

    #[test]
    fn every_topic_and_official_link_has_both_languages() -> anyhow::Result<()> {
        for language in [Language::Chinese, Language::English] {
            let catalog = crate::shared::i18n::catalog(language)?;
            for &(group, topics) in GROUPS {
                assert!(catalog.text(group).is_some());
                for topic in topics {
                    for suffix in ["title", "body", "next"] {
                        let id = format!("mail-guide-{}-{suffix}", topic.id());
                        assert!(catalog.text(&id).is_some_and(|s| !s.is_empty()), "{id}");
                    }
                    for &(label, source) in topic.sources() {
                        assert!(catalog.text(label).is_some());
                        assert_eq!(url::Url::parse(source)?.scheme(), "https");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn failed_smtp_with_good_incoming_mail_has_a_different_recovery_path() {
        let event = |check, outcome| Event { check, outcome };
        let refused = event(Check::Smtp, Outcome::Authentication);
        assert!(diagnosis(&[refused]) == Some(Auth));
        assert!(diagnosis(&[event(Check::Imap, Outcome::Ok), refused]) == Some(Smtp));
        assert!(diagnosis(&[refused, event(Check::Imap, Outcome::Tls)]) == Some(Tls));
        assert!(diagnosis(&[]).is_none());
    }
}
