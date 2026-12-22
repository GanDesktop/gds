//! Offline articles and the shortcut reference presented in the suite help layout.
#[cfg(test)]
mod tests;

use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        IconName, LinkProps, SelectFieldProps, SelectOption,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        help::{HelpPageProps, ShortcutHeadingProps, ShortcutSectionProps},
        settings::{SettingsCategoryProps, SettingsNavigationProps},
        sidebar::SidebarPresentation,
    },
};
use zgui::{prelude::*, vocab::Role};
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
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
pub(crate) struct View {
    page: RwSignal<Page, LocalStorage>,
}
impl View {
    pub(crate) fn new() -> Self {
        Self {
            page: RwSignal::new_local(Page::Article(Accounts)),
        }
    }
    pub(crate) fn open(self, topic: Option<Topic>) {
        self.page.set(topic.map_or(Page::Shortcuts, Page::Article));
    }

    fn select(self, group: Category) {
        if !group.contains(self.page.get_untracked()) {
            self.page.set(group.first());
        }
    }

    pub(crate) fn navigation(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
    ) -> AnyView {
        let items = CATEGORIES
            .iter()
            .copied()
            .map(|group| {
                AnyView::new(view! {
                    SettingsCategory(
                        label=Signal::derive_local(move || gds::i18n::text(group.label)),
                        icon=group.icon,
                        selected=Signal::derive_local(move || group.contains(self.page.get())),
                        shortcut=Signal::stored_local(None),
                        on_click=UnsyncCallback::new(move |()| self.select(group)),
                    )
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
        let options: Vec<SelectOption> = CATEGORIES
            .iter()
            .map(|group| SelectOption::new(group.label, text(group.label)))
            .collect();
        AnyView::new(view! {
            box(class = "mail-guide-compact-categories") {
                SelectField(
                    value = selected,
                    options = options,
                    label = text("mail-guide-categories"),
                )
            }
        })
    }

    fn article(self, topic: Topic, actions: Vec<AnyView>) -> AnyView {
        let sources = topic
            .sources()
            .iter()
            .map(|&(label, url)| {
                AnyView::new(view! {
                    Link(
                        href = url,
                        external = true,
                        on_open = UnsyncCallback::new(|target: String| {
                            if let Ok(parsed) = url::Url::parse(&target) {
                                Gds::current().ui().open_url(parsed);
                            }
                        }),
                    ) {{text(label)}}
                })
            })
            .collect::<Vec<_>>();
        let related = Page::Article(topic).category().topics.iter().copied()
            .filter(|other| *other != topic)
            .map(|other| AnyView::new(view! {
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                    icon=IconName::ChevronRight,on:click=move |_| self.page.set(Page::Article(other))) {{other.label("title")}}
            })).collect::<Vec<_>>();
        AnyView::new(view! {
            ShortcutSection {
                ShortcutHeading(a11y:label=topic.label("title")) {{topic.label("title")}}
                column(class="mail-guide-article") {
                    text(class="mail-guide-paragraph",a11y:label=topic.label("body")) {{topic.label("body")}}
                    text(class="mail-guide-paragraph",a11y:label=topic.label("next")) {{topic.label("next")}}
                    row(class="mail-guide-actions") {{actions}}
                    {(!sources.is_empty()).then(|| AnyView::new(view! {
                        row(class="mail-guide-actions") {{sources}}
                    }))}
                }
            }
            ShortcutSection {
                ShortcutHeading(a11y:label=text("mail-guide-related")) {{text("mail-guide-related")}}
                column(class="mail-guide-links") {{related}}
            }
        })
    }
    pub(crate) fn content(
        self,
        actions: impl Fn(Topic) -> Vec<AnyView> + Copy + 'static,
        shortcuts: fn() -> AnyView,
    ) -> AnyView {
        zgui::view::install_stylesheet("gds-mail-guide", include_css!("help/style.css"));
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
                            {match page {
                                Page::Shortcuts => shortcuts(),
                                Page::Article(topic) => self.article(topic, actions(topic)),
                            }}
                        }
                    })
                }}
            }
        })
    }
}
