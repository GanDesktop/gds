//! Routes offline help actions and diagnostics to the current mail workspace.
use super::{Mailbox, Subpage, keyboard::Keyboard};
pub(super) use crate::widgets::help::Topic;
use crate::{
    entities::diagnostics::{Check, Event, Outcome},
    widgets::help::View,
};
use Topic::{Accounts, Auth, Backup, Gmail, Microsoft, Netease, Offline, Privacy, Qq, Smtp, Tls};
use gds::{
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        sidebar::SidebarPresentation,
    },
};
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Guide(View);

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
        Self(View::new())
    }
    pub(super) fn show(self, mail: Mailbox, topic: Option<Topic>) {
        self.0.open(Some(topic.unwrap_or(Accounts)));
        mail.open_subpage(Subpage::Help);
    }
    pub(super) fn shortcuts(self, mail: Mailbox) {
        self.0.open(None);
        mail.open_subpage(Subpage::Help);
    }
    pub(super) fn troubleshoot(self, mail: Mailbox, checks: &[Event]) {
        self.show(mail, diagnosis(checks).or(Some(Auth)));
    }
    pub(super) fn navigation(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
    ) -> AnyView {
        self.0.navigation(presentation)
    }
    pub(super) fn content(self, mail: Mailbox) -> AnyView {
        self.0
            .content(move |topic| Self::actions(mail, topic), Keyboard::reference)
    }
    fn action(mail: Mailbox, label: &'static str, activate: impl Fn(Mailbox) + 'static) -> AnyView {
        AnyView::new(view! {
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                activate(mail);
            }) {{text(label)}}
        })
    }
    fn tool(mail: Mailbox, label: &'static str, open: fn(Mailbox)) -> AnyView {
        Self::action(mail, label, move |mail| {
            mail.close_subpage();
            open(mail);
        })
    }
    fn actions(mail: Mailbox, topic: Topic) -> Vec<AnyView> {
        let mut actions = Vec::new();
        match topic {
            Accounts | Auth | Smtp | Tls | Qq | Netease | Gmail | Microsoft => {
                actions.push(Self::action(mail, "mail-accounts-title", |m| {
                    m.workspace.show_accounts(m, false)
                }));
                actions.push(Self::action(mail, "mail-diag-title", |m| {
                    m.workspace.show_storage_diagnostics(m)
                }));
            }
            Offline => {
                if mail.account.with_value(|a| a.has_incoming()) {
                    actions.push(Self::action(mail, "mail-download-title", |m| {
                        m.workspace.show_page(m, super::workspace::Page::Storage)
                    }));
                    actions.push(Self::tool(mail, "mail-sync-tasks", |m| m.sync.show()));
                }
            }
            Privacy => {
                actions.push(Self::tool(mail, "mail-image-privacy", |m| {
                    m.privacy.show_settings()
                }));
                actions.push(Self::action(mail, "mail-diag-title", |m| {
                    m.workspace.show_storage_diagnostics(m)
                }));
            }
            Backup => {
                actions.push(Self::tool(mail, "mail-local-title", |m| m.archive.show(m)));
                actions.push(Self::action(mail, "mail-storage-title", |m| {
                    m.workspace.show_page(m, super::workspace::Page::Storage)
                }));
                actions.push(Self::action(mail, "mail-backup-title", |m| {
                    m.workspace.show_page(m, super::workspace::Page::Backup)
                }));
            }
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
