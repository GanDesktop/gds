//! Account-specific CardDAV sources, previews of both conflict versions, and offline mutations.
use super::{Contacts, Mailbox, avatar_initial, manager::binding, text};
use crate::widgets::field::LabeledInputProps;
use crate::{
    entities::contacts::dav::{Card, Change, Fields, Source},
    features::contacts::{self, carddav},
};
use anyhow::Result;
use gds::{
    t_untracked,
    ui::{
        AvatarProps, AvatarSize, BannerTone, CardProps, DescriptionListProps, DescriptionRowProps,
        DescriptionSize, FormFieldProps, IconName, IconProps, InlineBannerProps, TagProps, TagSize,
        TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{InputFieldProps, TextareaFieldProps},
    },
};
use std::sync::Arc;
use zgui::prelude::*;

#[derive(Clone)]
enum Screen {
    Sources,
    Add,
    Book(String),
    Credentials(Source),
    Forget(Source),
    Form(Source, Option<Arc<Card>>),
    Delete(Source, Arc<Card>),
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    screen: RwSignal<Screen, LocalStorage>,
    name: RwSignal<String>,
    url: RwSignal<String>,
    login: RwSignal<String>,
    password: RwSignal<String>,
    emails: RwSignal<String>,
    working: RwSignal<bool>,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            screen: RwSignal::new_local(Screen::Sources),
            name: RwSignal::new(String::new()),
            url: RwSignal::new(String::new()),
            login: RwSignal::new(String::new()),
            password: RwSignal::new(String::new()),
            emails: RwSignal::new(String::new()),
            working: RwSignal::new(false),
        }
    }

    pub fn reset(self) {
        self.password.set(String::new());
        self.screen.set(Screen::Sources);
    }

    fn open(self, screen: Screen) {
        self.password.set(String::new());
        self.screen.set(screen);
    }

    fn run(
        self,
        c: Contacts,
        mail: Mailbox,
        work: impl FnOnce() -> Result<Screen> + Send + 'static,
    ) {
        if self.working.get_untracked() {
            return;
        }
        self.working.set(true);
        c.notice.set(String::new());
        mail.tasks
            .run_blocking("Update CardDAV address book", work, move |out| {
                if self.working.try_get_untracked().is_none() {
                    return;
                }
                self.working.set(false);
                c.refresh(mail);
                match out {
                    Ok(next) => self.open(next),
                    Err(e) if matches!(carddav::http_status(&e), Some(401 | 403)) => {
                        c.notice.set(text("mail-dav-access-error"))
                    }
                    Err(e) => c.notice.set(format!("{e:#}")),
                }
            });
    }

    pub fn view(self, c: Contacts, mail: Mailbox) -> AnyView {
        AnyView::new(move || match self.screen.get() {
            Screen::Sources => self.sources(c),
            Screen::Add => self.connection(c, mail, None),
            Screen::Credentials(s) => self.connection(c, mail, Some(s)),
            Screen::Forget(s) => self.confirm_forget(c, mail, s),
            Screen::Book(id) => self.collection(c, mail, id),
            Screen::Form(s, card) => self.form(c, mail, s, card),
            Screen::Delete(s, card) => self.remove(c, mail, s, card),
        })
    }

    fn sources(self, c: Contacts) -> AnyView {
        let directories = c.directory.get();
        let add_btn = AnyView::new(view! {
            Button(
                size = ButtonSize::Sm,
                icon = IconName::Plus,
                on:click = move |_| {
                    self.url.set(String::new());
                    self.name.set(String::new());
                    self.login.set(String::new());
                    self.open(Screen::Add);
                },
            ) {{text("mail-dav-add")}}
        });
        if directories.remote.is_empty() {
            return c.empty_state(
                IconName::Globe,
                text("mail-contacts-remote-empty"),
                Some(add_btn),
            );
        }
        let cards: Vec<AnyView> = directories
            .remote
            .iter()
            .map(|(s, items)| {
                let id = s.id.clone();
                let label = s.label.clone();
                let login = s.login.clone();
                let count = t_untracked!("mail-contacts-count-people", count = items.len());
                let paused = s.blocked;
                let readonly = s.read_only;
                AnyView::new(view! {
                    control(
                        class = "mail-contact-row",
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:label = label.clone(),
                        on:click = move |_| {
                            c.filter.set(String::new());
                            self.open(Screen::Book(id.clone()));
                        },
                    ) {
                        Avatar(
                            size = AvatarSize::Md,
                            class = "mail-contact-avatar",
                            a11y:hidden = true,
                        ) {
                            Icon(name = IconName::Globe, size = 16.0) {}
                        }
                        column(class = "mail-contact-row-body") {
                            row(class = "mail-contact-row-head") {
                                text(class = "mail-contact-row-name") {{label}}
                                {paused.then(|| view! {
                                    Tag(pill = true, size = TagSize::Xs, outline = true, tone = TagTone::Warning) {{text("mail-dav-paused")}}
                                }.into_view())}
                                {(!paused && readonly).then(|| view! {
                                    Tag(pill = true, size = TagSize::Xs, outline = true) {{text("mail-dav-readonly")}}
                                }.into_view())}
                            }
                            text(class = "mail-contact-row-sub") {{format!("{login} · {count}")}}
                        }
                        Icon(name = IconName::ChevronRight, size = 16.0) {}
                    }
                })
            })
            .collect();
        AnyView::new(view! {
            row(class = "mail-contact-remote-head") {
                text(class = "mail-contact-card-title") {{text("mail-dav-sources")}}
                {add_btn}
            }
            Card(class = "mail-contact-card") {
                column(class = "mail-contact-card-list") {{cards}}
            }
        })
    }

    fn back(self, screen: Screen) -> AnyView {
        AnyView::new(view! {
            Button(
                size = ButtonSize::Sm,
                variant = ButtonVariant::Ghost,
                icon = IconName::ArrowLeft,
                on:click = move |_| self.open(screen.clone()),
            ) {{text("mail-account-back")}}
        })
    }

    fn connection(self, c: Contacts, mail: Mailbox, previous: Option<Source>) -> AnyView {
        let saved = previous.clone();
        let back = self.back(
            previous
                .as_ref()
                .map_or(Screen::Sources, |s| Screen::Book(s.id.clone())),
        );
        let heading = if previous.is_some() {
            text("mail-dav-reconnect")
        } else {
            text("mail-dav-add")
        };
        AnyView::new(view! {
            Card(class = "mail-contact-card mail-contact-editor-card") {
                row(class = "mail-contact-editor-head") {
                    text(class = "mail-contact-editor-title", a11y:role = Role::Heading) {{heading}}
                }
                column(class = "mail-contacts-inner") {
                    {previous.map_or_else(
                        || AnyView::new(view! {
                            column(class = "mail-contacts-inner") {
                                {field("mail-contacts-name", self.name, false)}
                                {field("mail-dav-url", self.url, false)}
                                {field("mail-account-username", self.login, false)}
                            }
                        }),
                        |s| AnyView::new(view! {
                            text(class = "mail-contact-row-sub") {{format!("{} · {}", s.label, s.login)}}
                        }),
                    )}
                    {field("mail-account-password", self.password, true)}
                }
                row(class = "mail-contacts-controls") {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::Plug,
                        disabled = Signal::derive_local(move || self.working.get() || mail.offline.get()),
                        on:click = move |_| {
                            let account = mail.account.get_value();
                            let owner = contacts::scope(&account);
                            let password = self.password.get_untracked();
                            let name = self.name.get_untracked();
                            let url = self.url.get_untracked();
                            let login = self.login.get_untracked();
                            let saved = saved.clone();
                            self.run(c, mail, move || {
                                let network = |cmd: &mut std::process::Command| account.configure_network(cmd);
                                let id = if let Some(s) = saved {
                                    carddav::reconnect(&owner, &s.id, &password, &network)?;
                                    s.id
                                } else {
                                    carddav::add(&owner, &name, &url, &login, &password, &network)?
                                };
                                Ok(Screen::Book(id))
                            });
                        },
                    ) {{text("mail-dav-connect")}}
                    {back}
                }
            }
        })
    }

    fn confirm_forget(self, c: Contacts, mail: Mailbox, s: Source) -> AnyView {
        let back = self.back(Screen::Book(s.id.clone()));
        AnyView::new(view! {
            Card(class = "mail-contact-card mail-contact-editor-card") {
                text(class = "mail-contact-editor-title") {{s.label.clone()}}
                text(class = "mail-contacts-hint-copy") {{text("mail-dav-forget-hint")}}
                row(class = "mail-contacts-controls") {
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Destructive,
                        on:click = move |_| {
                            let owner = contacts::scope(&mail.account.get_value());
                            let id = s.id.clone();
                            self.run(c, mail, move || {
                                carddav::forget(&owner, &id)?;
                                Ok(Screen::Sources)
                            });
                        },
                    ) {{text("mail-dav-forget")}}
                    {back}
                }
            }
        })
    }

    fn collection(self, c: Contacts, mail: Mailbox, id: String) -> AnyView {
        let dir = c.directory.get();
        let Some((s, _)) = dir.remote.iter().find(|(s, _)| s.id == id) else {
            return self.sources(c);
        };
        let label = s.label.clone();
        let s = s.clone();
        let renew = s.clone();
        let forget = s.clone();
        let add = s.clone();
        let rows_id = id.clone();
        AnyView::new(view! {
            Card(class = "mail-contact-hero") {
                row(class = "mail-contact-hero-top") {
                    {self.back(Screen::Sources)}
                    column(class = "mail-contact-hero-meta") {
                        text(class = "mail-contact-hero-name", a11y:role = Role::Heading) {{label}}
                        text(class = "mail-contact-hero-sub") {{s.login.clone()}}
                    }
                }
                {(s.blocked || s.read_only).then(|| view! {
                    InlineBanner(
                        tone = BannerTone::Warning,
                        compact = true,
                        summary = text(if s.blocked { "mail-dav-paused" } else { "mail-dav-readonly" }),
                    )
                }.into_view())}
                row(class = "mail-contact-actions") {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::RefreshCw,
                        disabled = Signal::derive_local(move || mail.offline.get() || s.blocked || self.working.get()),
                        on:click = move |_| {
                            let account = mail.account.get_value();
                            let id = id.clone();
                            self.run(c, mail, move || {
                                carddav::synchronize(
                                    &contacts::scope(&account),
                                    &id,
                                    &|cmd| account.configure_network(cmd),
                                )?;
                                Ok(Screen::Book(id))
                            });
                        },
                    ) {{text("mail-dav-sync")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        icon = IconName::Plus,
                        disabled = s.read_only,
                        on:click = move |_| self.open_form(add.clone(), None),
                    ) {{text("mail-contacts-new-person")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Ghost,
                        on:click = move |_| self.open(Screen::Credentials(renew.clone())),
                    ) {{text("mail-dav-reconnect")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Ghost,
                        on:click = move |_| self.open(Screen::Forget(forget.clone())),
                    ) {{text("mail-dav-forget")}}
                }
            }
            row(class = "mail-contacts-toolbar") {
                InputField(
                    label = text("mail-contacts-search"),
                    placeholder = text("mail-contacts-search"),
                    compact = true,
                    value = binding(c.filter),
                ) {}
            }
            Card(class = "mail-contact-card") {
                column(class = "mail-contact-card-list") {{move || self.rows(c, &rows_id)}}
            }
        })
    }

    fn rows(self, c: Contacts, id: &str) -> Vec<AnyView> {
        let dir = c.directory.get();
        let Some((s, cards)) = dir.remote.iter().find(|(s, _)| s.id == id) else {
            return vec![];
        };
        let term = c.filter.get().trim().to_lowercase();
        let cap = c.limit.get();
        let mut visible = cards
            .iter()
            .filter(|card| {
                term.is_empty()
                    || card
                        .fields()
                        .or_else(|| card.server.as_ref().map(|r| &r.fields))
                        .is_some_and(|f| {
                            f.name.to_lowercase().contains(&term)
                                || f.emails.iter().any(|a| a.to_lowercase().contains(&term))
                        })
                    || card.conflict
            })
            .peekable();
        let mut rows: Vec<AnyView> = visible
            .by_ref()
            .take(cap)
            .map(|card| {
                let fields = card
                    .fields()
                    .or_else(|| card.server.as_ref().map(|r| &r.fields));
                let name = fields.map_or_else(|| card.href.clone(), |f| f.name.clone());
                let emails = fields.map(|f| f.emails.join(", ")).unwrap_or_default();
                let initial = avatar_initial(&name);
                let badge = if card.conflict {
                    Some((text("mail-dav-conflict"), true))
                } else if card.pending.is_some() {
                    Some((text("mail-dav-pending"), false))
                } else {
                    None
                };
                let source = s.clone();
                let card = Arc::new(card.clone());
                AnyView::new(view! {
                    control(
                        class = "mail-contact-row",
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:label = format!("{name} · {emails}"),
                        on:click = move |_| self.open_form(source.clone(), Some(card.clone())),
                    ) {
                        Avatar(
                            size = AvatarSize::Sm,
                            fallback = initial,
                            class = "mail-contact-avatar-sm",
                            a11y:hidden = true,
                        )
                        column(class = "mail-contact-row-body") {
                            row(class = "mail-contact-row-head") {
                                text(class = "mail-contact-row-name") {{name}}
                                {badge.map(|(label, warn)| {
                                    let tone = if warn { TagTone::Warning } else { TagTone::Default };
                                    view! {
                                        Tag(pill = true, size = TagSize::Xs, outline = true, tabular = true, tone = tone) {{label}}
                                    }.into_view()
                                })}
                            }
                            {(!emails.is_empty()).then(|| view! {
                                text(class = "mail-contact-row-sub") {{emails}}
                            }.into_view())}
                        }
                    }
                })
            })
            .collect();
        if visible.peek().is_some() {
            rows.push(c.more());
        }
        if rows.is_empty() {
            rows.push(c.empty_state(IconName::User, text("mail-contacts-empty"), None));
        }
        rows
    }

    fn open_form(self, s: Source, card: Option<Arc<Card>>) {
        let fields = card.as_ref().and_then(|c| c.fields());
        self.name
            .set(fields.map_or_else(String::new, |f| f.name.clone()));
        self.emails
            .set(fields.map_or_else(String::new, |f| f.emails.join("\n")));
        self.open(Screen::Form(s, card));
    }

    fn form(self, c: Contacts, mail: Mailbox, s: Source, card: Option<Arc<Card>>) -> AnyView {
        let back = self.back(Screen::Book(s.id.clone()));
        let id = s.id.clone();
        let old = card.clone();
        let del = card.clone();
        let source = s.clone();
        let pending = card.as_ref().is_some_and(|r| r.pending.is_some());
        let conflict = card.as_ref().is_some_and(|r| r.conflict);
        let editable = !s.read_only
            && card
                .as_ref()
                .is_none_or(|r| r.server.as_ref().is_none_or(|s| s.editable))
            && !conflict;
        let known = card.as_ref().and_then(|r| r.server.as_ref());
        let server = contact_version("mail-dav-server", known.map(|r| &r.fields));
        let local = contact_version("mail-dav-local", card.as_ref().and_then(|r| r.fields()));
        let emails_node = NodeRef::new();
        let emails_label = NodeRef::new();
        AnyView::new(view! {
            Card(class = "mail-contact-card mail-contact-editor-card") {
                row(class = "mail-contact-editor-head") {
                    text(class = "mail-contact-editor-title", a11y:role = Role::Heading) {{s.label.clone()}}
                }
                {if conflict {
                    AnyView::new(view! {
                        column(class = "mail-contacts-inner") {
                            text(class = "mail-contacts-section-title") {{text("mail-dav-conflict")}}
                            DescriptionList(size = DescriptionSize::Sm, bordered = true) {
                                {server}
                                {local}
                            }
                        }
                    })
                } else if editable {
                    AnyView::new(view! {
                        column(class = "mail-contacts-inner") {
                            {field("mail-contacts-name", self.name, false)}
                            FormField(
                                label = text("mail-contacts-emails"),
                                label_ref = emails_label,
                                for_control = emails_node,
                                class = "mail-contact-field-group",
                            ) {
                                TextareaField(
                                    node_ref = emails_node,
                                    labelled_by = emails_label,
                                    class = "mail-contacts-emails",
                                    label = text("mail-contacts-emails"),
                                    value = binding(self.emails),
                                )
                            }
                        }
                    })
                } else {
                    AnyView::new(view! {
                        DescriptionList(size = DescriptionSize::Sm, bordered = true) {
                            {server}
                        }
                    })
                }}
                row(class = "mail-contact-editor-footer") {
                    row(class = "mail-contacts-controls") {
                        {editable.then(|| AnyView::new(view! {
                            Button(
                                size = ButtonSize::Sm,
                                disabled = Signal::derive_local(move || self.working.get()),
                                on:click = move |_| {
                                    let owner = contacts::scope(&mail.account.get_value());
                                    let id = id.clone();
                                    let old = old.clone();
                                    let name = self.name.get_untracked();
                                    let emails = self
                                        .emails
                                        .get_untracked()
                                        .lines()
                                        .map(str::trim)
                                        .filter(|v| !v.is_empty())
                                        .map(str::to_owned)
                                        .collect::<Vec<_>>();
                                    self.run(c, mail, move || {
                                        let f = Fields::checked(&name, &emails)?;
                                        let edit = if let Some(r) = old.as_ref() {
                                            carddav::Edit::Change(&r.href, r.revision, Change::Save(f))
                                        } else {
                                            carddav::Edit::Create(f)
                                        };
                                        carddav::edit(&owner, &id, edit)?;
                                        Ok(Screen::Book(id))
                                    });
                                },
                            ) {{text("mail-contacts-save")}}
                        }))}
                        {card.filter(|_| pending).into_iter().flat_map(|r| {
                            [false, true].into_iter().filter(|&local| !local || conflict).map(|local| {
                                let id = s.id.clone();
                                let r = r.clone();
                                AnyView::new(view! {
                                    Button(
                                        size = ButtonSize::Sm,
                                        variant = ButtonVariant::Outline,
                                        disabled = Signal::derive_local(move || self.working.get()),
                                        on:click = move |_| {
                                            let owner = contacts::scope(&mail.account.get_value());
                                            let id = id.clone();
                                            let r = r.clone();
                                            self.run(c, mail, move || {
                                                carddav::edit(
                                                    &owner,
                                                    &id,
                                                    carddav::Edit::Resolve(&r.href, r.revision, local),
                                                )?;
                                                Ok(Screen::Book(id))
                                            });
                                        },
                                    ) {{text(if local { "mail-dav-keep-local" } else { "mail-dav-use-server" })}}
                                })
                            }).collect::<Vec<_>>()
                        }).collect::<Vec<_>>()}
                        {back}
                    }
                    {del.filter(|_| editable).map(|r| AnyView::new(view! {
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Ghost,
                            icon = IconName::Trash,
                            disabled = Signal::derive_local(move || self.working.get()),
                            on:click = move |_| self.open(Screen::Delete(source.clone(), r.clone())),
                        ) {{text("mail-contacts-delete")}}
                    }))}
                }
            }
        })
    }

    fn remove(self, c: Contacts, mail: Mailbox, s: Source, card: Arc<Card>) -> AnyView {
        let back = self.back(Screen::Form(s.clone(), Some(card.clone())));
        let name = card
            .fields()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| card.href.clone());
        let prompt = t_untracked!("mail-contacts-delete-prompt", name = name);
        AnyView::new(view! {
            Card(class = "mail-contact-card mail-contact-editor-card") {
                text(class = "mail-contact-delete-text") {{prompt}}
                row(class = "mail-contacts-controls") {
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Destructive,
                        disabled = Signal::derive_local(move || self.working.get()),
                        on:click = move |_| {
                            let owner = contacts::scope(&mail.account.get_value());
                            let card = card.clone();
                            let id = s.id.clone();
                            self.run(c, mail, move || {
                                carddav::edit(
                                    &owner,
                                    &id,
                                    carddav::Edit::Change(&card.href, card.revision, Change::Delete),
                                )?;
                                Ok(Screen::Book(id))
                            });
                        },
                    ) {{text("mail-contacts-confirm-delete")}}
                    {back}
                }
            }
        })
    }
}

fn field(key: &'static str, value: RwSignal<String>, secure: bool) -> AnyView {
    AnyView::new(view! { LabeledInput(label = text(key), value = binding(value), secure = secure) })
}

fn contact_version(key: &'static str, fields: Option<&Fields>) -> AnyView {
    let name = fields.map_or_else(|| text("mail-dav-deleted"), |f| f.name.clone());
    let addresses = fields
        .map(|f| f.emails.join(", "))
        .filter(|s| !s.is_empty());
    AnyView::new(view! {
        DescriptionRow(label = text(key)) {
            column(class = "mail-contacts-version-value") {
                text {{name}}
                {addresses.map(|list| view! { text(class = "mail-contacts-version-address") {{list}} })}
            }
        }
    })
}
