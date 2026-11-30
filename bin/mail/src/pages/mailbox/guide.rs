//! Offline reference and direct recovery actions for the current mail workspace.
use super::{Mailbox, Subpage, keyboard::Keyboard};
use crate::entities::diagnostics::{Check, Event, Outcome};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps, NavItemProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        help::{HelpPageProps, ShortcutHeadingProps},
        settings::SettingsNavigationProps,
        sidebar::SidebarPresentation,
    },
};
use zgui::{prelude::*, vocab::Role};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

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

#[derive(Clone, Copy)]
struct Category {
    label: &'static str,
    icon: IconName,
    topics: &'static [Topic],
}

const CATEGORIES: &[Category] = &[
    Category {
        label: "mail-guide-getting-started",
        icon: IconName::BookOpen,
        topics: &[Accounts, Offline, Privacy, Backup],
    },
    Category {
        label: "mail-guide-problems",
        icon: IconName::Wrench,
        topics: &[Auth, Smtp, Tls],
    },
    Category {
        label: "mail-guide-providers",
        icon: IconName::Globe,
        topics: &[Qq, Netease, Gmail, Microsoft],
    },
    Category {
        label: "mail-keys-title",
        icon: IconName::List,
        topics: &[],
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Article(Topic),
    Shortcuts,
}

impl Category {
    fn contains(self, page: Page) -> bool {
        match page {
            Page::Article(topic) => self.topics.contains(&topic),
            Page::Shortcuts => self.topics.is_empty(),
        }
    }
    fn navigation_label(self) -> &'static str {
        match self.label {
            "mail-guide-problems" => "mail-guide-nav-problems",
            "mail-guide-providers" => "mail-guide-nav-providers",
            other => other,
        }
    }
    fn first(self) -> Page {
        self.topics
            .first()
            .copied()
            .map_or(Page::Shortcuts, Page::Article)
    }
}
impl Page {
    fn category(self) -> &'static Category {
        CATEGORIES
            .iter()
            .find(|group| group.contains(self))
            .expect("mail help categories cover each page")
    }
}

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
    page: RwSignal<Page, LocalStorage>,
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
            page: RwSignal::new_local(Page::Article(Accounts)),
        }
    }

    pub(super) fn show(self, mail: Mailbox, topic: Option<Topic>) {
        self.page.set(Page::Article(topic.unwrap_or(Accounts)));
        mail.open_subpage(Subpage::Help);
    }

    pub(super) fn shortcuts(self, mail: Mailbox) {
        self.page.set(Page::Shortcuts);
        mail.open_subpage(Subpage::Help);
    }

    pub(super) fn troubleshoot(self, mail: Mailbox, checks: &[Event]) {
        self.show(mail, diagnosis(checks).or(Some(Auth)));
    }

    fn select(self, group: Category) {
        if !group.contains(self.page.get_untracked()) {
            self.page.set(group.first());
        }
    }

    pub(super) fn navigation(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
    ) -> AnyView {
        let items = CATEGORIES
            .iter()
            .copied()
            .map(|group| {
                AnyView::new(view! {
                    NavItem(selected=Signal::derive_local(move || group.contains(self.page.get())),
                        tooltip=text(group.label), a11y:label=text(group.label),
                        icon=AnyView::new(view!{Icon(name=group.icon,size=18.)}),
                        label=AnyView::new(text(group.navigation_label())),
                        on_click=UnsyncCallback::new(move |_| self.select(group))) {}
                })
            })
            .collect::<Vec<_>>();
        AnyView::new(view! {
            SettingsNavigation(presentation=presentation,label=text("mail-guide-title")) {{items}}
        })
    }

    fn compact_navigation(self) -> AnyView {
        let selected = Binding::controlled(
            Signal::derive_local(move || self.page.get().category().label.to_owned()),
            move |key| {
                if let Some(group) = CATEGORIES.iter().find(|g| g.label == key) {
                    self.select(*group);
                }
            },
        );
        let entries = || {
            CATEGORIES
                .iter()
                .map(|group| {
                    let title = text(group.label);
                    AnyView::new(
                        view! { SelectItem(value=group.label,text=title.clone()) {{title}} },
                    )
                })
                .collect::<Vec<_>>()
        };
        AnyView::new(view! {box(class="mail-guide-compact-categories"){
            Select(value=selected) {
                SelectTrigger(label=text("mail-guide-categories")) { SelectValue() }
                SelectContent {{entries()}}
            }
        }})
    }

    fn action(mail: Mailbox, label: &'static str, activate: fn(Mailbox)) -> AnyView {
        AnyView::new(view! {
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                mail.close_subpage();
                activate(mail);
            }) {{text(label)}}
        })
    }
    fn article(self, mail: Mailbox, topic: Topic) -> AnyView {
        let mut actions = Vec::new();
        match topic {
            Accounts | Auth | Smtp | Tls | Qq | Netease | Gmail | Microsoft => {
                actions.push(Self::action(mail, "mail-accounts-title", |m| {
                    m.workspace.show_accounts(m, false)
                }));
                actions.push(Self::action(mail, "mail-diag-title", |m| {
                    m.diagnostics.show(m)
                }));
            }
            Offline => {
                if mail.account.with_value(|a| a.has_incoming()) {
                    actions.push(Self::action(mail, "mail-download-title", |m| {
                        m.downloads.show(m)
                    }));
                }
                actions.push(Self::action(mail, "mail-sync-tasks", |m| m.sync.show()));
            }
            Privacy => {
                actions.push(Self::action(mail, "mail-image-privacy", |m| {
                    m.privacy.show_settings()
                }));
                actions.push(Self::action(mail, "mail-diag-title", |m| {
                    m.diagnostics.show(m)
                }));
            }
            Backup => {
                actions.push(Self::action(mail, "mail-local-title", |m| {
                    m.archive.show(m)
                }));
                actions.push(Self::action(mail, "mail-storage-title", |m| {
                    m.storage.show(m)
                }));
            }
        }
        let sources=topic.sources().iter().map(|&(label,url)|AnyView::new(view!{
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::ExternalLink,on:click=move |_|{
                if let Ok(url)=url::Url::parse(url) { Gds::current().ui().open_url(url); }
            }) {{text(label)}}
        })).collect::<Vec<_>>();
        let related = Page::Article(topic).category().topics.iter().copied()
            .filter(|other| *other != topic)
            .map(|other| AnyView::new(view! {
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                    icon=IconName::ChevronRight,on:click=move |_| self.page.set(Page::Article(other))) {{other.label("title")}}
            })).collect::<Vec<_>>();
        AnyView::new(view! {column(class="mail-guide-article") {
            text(class="mail-guide-article-heading",a11y:role=Role::Heading,a11y:label=topic.label("title")) {{topic.label("title")}}
            text(class="mail-guide-paragraph",a11y:label=topic.label("body")) {{topic.label("body")}}
            text(class="mail-guide-paragraph",a11y:label=topic.label("next")) {{topic.label("next")}}
            row(class="mail-guide-actions") {{actions}}
            {(!sources.is_empty()).then(|| AnyView::new(view! {
                row(class="mail-guide-actions") {{sources}}
            }))}
            column(class="mail-guide-related") {
                ShortcutHeading(a11y:label=text("mail-guide-related")) {{text("mail-guide-related")}}
                {related}
            }
        }})
    }

    pub(super) fn content(self, mail: Mailbox) -> AnyView {
        zgui::view::install_stylesheet("gds-mail-guide", include_str!("guide.css"));
        // Take focus once when entering Help; article changes keep the same focus surface.
        let focus = NodeRef::new();
        let on_mount = zgui::reactive::RenderEffect::new(move |previous: Option<bool>| {
            let mounted = focus.get().is_some();
            if mounted && previous != Some(true) {
                focus.focus();
            }
            mounted
        });
        zgui::reactive::on_cleanup_local(move || drop(on_mount));
        let picker = self.compact_navigation();
        AnyView::new(view! {
            column(class="mail-guide-content",node_ref=focus,tabindex=Focus::Sequential,
                a11y:role=Role::Group,a11y:label=text("mail-guide-title")) {
                {picker}
                {move || {
                    let page = self.page.get();
                    // Mount a fresh scroll area when following an article or a diagnostic link.
                    AnyView::new(view! {
                        HelpPage(class="mail-guide-page") {
                            text(class="mail-guide-category-heading",a11y:role=Role::Heading,a11y:label=text(page.category().label)) {{text(page.category().label)}}
                            {match page {Page::Shortcuts => Keyboard::reference(),Page::Article(topic) => self.article(mail,topic)}}
                        }
                    })
                }}
            }
        })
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
            for key in ["mail-guide-categories", "mail-guide-related"] {
                assert!(catalog.text(key).is_some(), "{key}");
            }
            for group in CATEGORIES {
                assert!(catalog.text(group.label).is_some());
                assert!(catalog.text(group.navigation_label()).is_some());
                assert!(group.contains(group.first()));
                for topic in group.topics {
                    assert_eq!(
                        CATEGORIES
                            .iter()
                            .filter(|g| g.contains(Page::Article(*topic)))
                            .count(),
                        1
                    );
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
