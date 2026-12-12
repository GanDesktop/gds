use super::*;
use crate::{
    entities::contacts::{Group, Person, email_key, group_key},
    features::contacts::Mailbox as ContactMailbox,
    shared::clipboard,
    widgets::field::LabeledInputProps,
};
use gds::{
    i18n, t_untracked,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{FieldLabelProps, InputFieldProps, TextareaFieldProps},
        page::{ContentPageProps, PageContentProps, PageNoticeProps},
        settings::{SettingsCategoryProps, SettingsNavigationProps},
        sidebar::SidebarPresentation,
    },
};
use zgui_ui_primitives::Binding;

impl Tab {
    const ALL: [Self; 5] = [
        Self::People,
        Self::Groups,
        Self::Recent,
        Self::Hidden,
        Self::Remote,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::People => "mail-contacts-people",
            Self::Groups => "mail-contacts-groups",
            Self::Recent => "mail-contacts-recent",
            Self::Hidden => "mail-contacts-hidden",
            Self::Remote => "mail-dav-sources",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::People => IconName::User,
            Self::Groups => IconName::Users,
            Self::Recent => IconName::Clock,
            Self::Hidden => IconName::Eye,
            Self::Remote => IconName::Globe,
        }
    }
}

pub(super) fn binding(s: RwSignal<String>) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || s.get()), move |v| s.set(v))
}

fn activate_on_key(event: &mut EventCx<'_, events::KeyDown>, action: impl FnOnce()) {
    let activate = matches!(
        event.key,
        zgui::vocab::Key::Named(zgui::vocab::NamedKey::Enter)
    ) || matches!(
        event.key,
        zgui::vocab::Key::Character(ref ch) if ch == " "
    );
    if activate {
        event.prevent_default();
        event.stop_propagation();
        action();
    }
}

impl Contacts {
    pub(in crate::pages::mailbox) fn navigation(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
    ) -> AnyView {
        AnyView::new(view! {
            SettingsNavigation(
                presentation = presentation,
                label = text("mail-contacts"),
            ) {
                {Tab::ALL.map(|destination| AnyView::new(view! {
                    SettingsCategory(
                        label = Signal::derive_local(move || i18n::text(destination.key())),
                        icon = destination.icon(),
                        selected = Signal::derive_local(move || self.tab.get() == destination),
                        shortcut = Signal::stored_local(None),
                        on_click = UnsyncCallback::new(move |()| self.switch(destination)),
                    )
                })).into_iter().collect::<Vec<_>>()}
            }
        })
    }

    pub(in crate::pages::mailbox) fn toolbar_title(self) -> Signal<String, LocalStorage> {
        Signal::derive_local(move || {
            format!(
                "{} › {}",
                i18n::text("mail-contacts"),
                i18n::text(self.tab.get().key())
            )
        })
    }

    pub(in crate::pages::mailbox) fn page(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            ContentPage {
                {move || self.notice.with(|s| !s.is_empty()).then(|| view! {
                    PageNotice(a11y:role = Role::Alert) { text {{move || self.notice.get()}} }
                }.into_view())}
                PageContent(class = "mail-contacts-content") {
                    {move || match self.tab.get() {
                        Tab::People | Tab::Groups => self.master_detail(mail, self.tab.get()),
                        Tab::Recent => self.recent_view(mail),
                        Tab::Hidden => self.hidden_view(mail),
                        Tab::Remote => AnyView::new(view! {
                            scroll(class = "mail-contacts-single") {
                                column(class = "mail-contacts-single-inner") {
                                    {self.remote.view(self, mail)}
                                }
                            }
                        }),
                    }}
                }
            }
        })
    }

    fn master_detail(self, mail: Mailbox, tab: Tab) -> AnyView {
        let is_people = tab == Tab::People;
        let new_label = if is_people {
            text("mail-contacts-new-person")
        } else {
            text("mail-contacts-new-group")
        };
        AnyView::new(view! {
            row(
                class = "mail-contacts-split",
                attr:data-editing = move || self.editing.with(|e| e.is_some()).then(|| String::from("true")),
            ) {
                column(class = "mail-contacts-master") {
                    row(class = "mail-contacts-toolbar") {
                        InputField(
                            label = text("mail-contacts-search"),
                            placeholder = text("mail-contacts-search"),
                            compact = true,
                            value = binding(self.filter),
                        ) {}
                        Button(
                            size = ButtonSize::Sm,
                            icon = IconName::Plus,
                            on:click = move |_| {
                                if is_people {
                                    self.edit(Edit::Person(None), String::new(), String::new(), vec![]);
                                } else {
                                    self.edit(Edit::Group(None), String::new(), String::new(), vec![]);
                                }
                            },
                        ) {{new_label}}
                    }
                    row(class = "mail-contacts-meta-bar") {
                        text(class = "mail-contacts-count") {{move || {
                            let dir = self.directory.get();
                            let count = if is_people {
                                dir.catalogue.people.len()
                            } else {
                                dir.catalogue.groups.len()
                            };
                            if is_people {
                                t_untracked!("mail-contacts-count-people", count = count)
                            } else {
                                t_untracked!("mail-contacts-count-groups", count = count)
                            }
                        }}}
                    }
                    scroll(class = "mail-contacts-list") {
                        column(class = "mail-contacts-list-inner") {
                            {move || if is_people {
                                self.people_rows()
                            } else {
                                self.group_rows()
                            }}
                        }
                    }
                }
                scroll(class = "mail-contacts-detail") {
                    column(class = "mail-contacts-detail-inner") {
                        {move || match self.editing.get() {
                            Some(edit) => self.editor_card(mail, edit),
                            None if is_people => self.person_detail(mail),
                            None => self.group_detail(mail),
                        }}
                    }
                }
            }
        })
    }

    fn filtered_people(&self) -> Vec<Person> {
        let dir = self.directory.get();
        let term = self.filter.get().trim().to_lowercase();
        dir.catalogue
            .people
            .iter()
            .filter(|p| {
                term.is_empty()
                    || p.name.to_lowercase().contains(&term)
                    || p.addresses
                        .iter()
                        .any(|a| a.email.to_lowercase().contains(&term))
            })
            .cloned()
            .collect()
    }

    fn filtered_groups(&self) -> Vec<Group> {
        let dir = self.directory.get();
        let term = self.filter.get().trim().to_lowercase();
        dir.catalogue
            .groups
            .iter()
            .filter(|g| term.is_empty() || g.name.to_lowercase().contains(&term))
            .cloned()
            .collect()
    }

    fn active_person(&self) -> Option<Person> {
        let list = self.filtered_people();
        let chosen = self.selected.get();
        chosen
            .as_deref()
            .and_then(|id| list.iter().find(|p| p.id == id))
            .or_else(|| list.first())
            .cloned()
    }

    fn active_group(&self) -> Option<Group> {
        let list = self.filtered_groups();
        let chosen = self.selected.get();
        chosen
            .as_deref()
            .and_then(|id| list.iter().find(|g| g.id == id))
            .or_else(|| list.first())
            .cloned()
    }

    fn people_rows(self) -> Vec<AnyView> {
        let list = self.filtered_people();
        let limit = self.limit.get();
        let active_id = self.active_person().map(|p| p.id);
        let editing = self.editing.with(|e| e.is_some());
        if list.is_empty() {
            return vec![self.empty_state(IconName::User, text("mail-contacts-empty"), None)];
        }
        let mut rows = Vec::new();
        for person in list.iter().take(limit) {
            let is_selected = !editing && active_id.as_deref() == Some(person.id.as_str());
            let initial = avatar_initial(&person.name);
            let name = person.name.clone();
            let primary_email = person
                .addresses
                .first()
                .map(|a| a.email.clone())
                .unwrap_or_default();
            let extra = person.addresses.len().saturating_sub(1);
            let a11y_label = if primary_email.is_empty() {
                name.clone()
            } else {
                format!("{name} · {primary_email}")
            };
            let click_id = person.id.clone();
            let key_id = person.id.clone();
            rows.push(AnyView::new(view! {
                control(
                    class = "mail-contact-row",
                    attr:data-selected = is_selected.then(|| String::from("true")),
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:label = a11y_label,
                    on:click = move |_| self.select_item(click_id.clone()),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        activate_on_key(ev, || self.select_item(key_id.clone()));
                    },
                ) {
                    box(class = "mail-contact-avatar", a11y:hidden = true) {
                        text {{initial}}
                    }
                    column(class = "mail-contact-row-body") {
                        row(class = "mail-contact-row-head") {
                            text(class = "mail-contact-row-name") {{name}}
                            {(extra > 0).then(|| view! {
                                text(class = "mail-contact-pill") {{format!("+{extra}")}}
                            }.into_view())}
                        }
                        {(!primary_email.is_empty()).then(|| view! {
                            text(class = "mail-contact-row-sub") {{primary_email}}
                        }.into_view())}
                    }
                }
            }));
        }
        if list.len() > limit {
            rows.push(self.more());
        }
        rows
    }

    fn group_rows(self) -> Vec<AnyView> {
        let dir = self.directory.get();
        let list = self.filtered_groups();
        let limit = self.limit.get();
        let active_id = self.active_group().map(|g| g.id);
        let editing = self.editing.with(|e| e.is_some());
        if list.is_empty() {
            return vec![self.empty_state(IconName::Users, text("mail-contacts-empty"), None)];
        }
        let mut rows = Vec::new();
        for group in list.iter().take(limit) {
            let is_selected = !editing && active_id.as_deref() == Some(group.id.as_str());
            let resolved = dir.group(&group.members);
            let name = group.name.clone();
            let count_text = t_untracked!("mail-contacts-count-members", count = resolved.len());
            let a11y_label = format!("{name} ({count_text})");
            let click_id = group.id.clone();
            let key_id = group.id.clone();
            rows.push(AnyView::new(view! {
                control(
                    class = "mail-contact-row",
                    attr:data-selected = is_selected.then(|| String::from("true")),
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:label = a11y_label,
                    on:click = move |_| self.select_item(click_id.clone()),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        activate_on_key(ev, || self.select_item(key_id.clone()));
                    },
                ) {
                    box(class = "mail-contact-avatar", a11y:hidden = true) {
                        Icon(name = IconName::Users, size = 16.0) {}
                    }
                    column(class = "mail-contact-row-body") {
                        row(class = "mail-contact-row-head") {
                            text(class = "mail-contact-row-name") {{name}}
                        }
                        text(class = "mail-contact-row-sub") {{count_text}}
                    }
                }
            }));
        }
        if list.len() > limit {
            rows.push(self.more());
        }
        rows
    }

    fn person_detail(self, mail: Mailbox) -> AnyView {
        let Some(person) = self.active_person() else {
            return self.empty_state(
                IconName::User,
                text("mail-contacts-select-hint"),
                Some(AnyView::new(view! {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::Plus,
                        on:click = move |_| self.edit(Edit::Person(None), String::new(), String::new(), vec![]),
                    ) {{text("mail-contacts-new-person")}}
                })),
            );
        };
        let dir = self.directory.get();
        let initial = avatar_initial(&person.name);
        let name = person.name.clone();
        let delete_prompt = t_untracked!("mail-contacts-delete-prompt", name = name.clone());
        let subtitle = format!(
            "{} · {}",
            text("mail-contacts-people"),
            t_untracked!(
                "mail-contacts-count-addresses",
                count = person.addresses.len()
            )
        );
        let primary_to = person
            .addresses
            .first()
            .map(|a| {
                ContactMailbox {
                    name: person.name.clone(),
                    email: a.email.clone(),
                }
                .display()
            })
            .unwrap_or_default();
        let can_compose = !primary_to.is_empty();
        let edit_person = person.clone();
        let del_id = person.id.clone();
        let del_rev = person.revision;
        let busy = Signal::derive_local(move || self.busy.get());

        let address_ids: Vec<&str> = person.addresses.iter().map(|a| a.id.as_str()).collect();
        let member_groups: Vec<(String, String)> = dir
            .catalogue
            .groups
            .iter()
            .filter(|g| g.members.iter().any(|m| address_ids.contains(&m.as_str())))
            .map(|g| (g.id.clone(), g.name.clone()))
            .collect();

        let address_rows: Vec<AnyView> = person
            .addresses
            .iter()
            .map(|addr| {
                let email = addr.email.clone();
                let copy_val = addr.email.clone();
                let send_to = ContactMailbox {
                    name: person.name.clone(),
                    email: addr.email.clone(),
                }
                .display();
                AnyView::new(view! {
                    row(class = "mail-contact-address-row") {
                        text(class = "mail-contact-address-value") {{email}}
                        row(class = "mail-contact-address-actions") {
                            IconButton(
                                icon = IconName::Copy,
                                label = text("mail-contacts-copy"),
                                on:click = move |_| clipboard::copy(copy_val.clone(), mail.status),
                            )
                            IconButton(
                                icon = IconName::Send,
                                label = text("mail-contacts-compose"),
                                on:click = move |_| self.compose_to(mail, send_to.clone()),
                            )
                        }
                    }
                })
            })
            .collect();

        let group_section = (!member_groups.is_empty()).then(|| {
            let chips: Vec<AnyView> = member_groups
                .into_iter()
                .map(|(gid, gname)| {
                    AnyView::new(view! {
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Outline,
                            icon = IconName::Users,
                            on:click = move |_| {
                                self.switch(Tab::Groups);
                                self.selected.set(Some(gid.clone()));
                            },
                        ) {{gname}}
                    })
                })
                .collect();
            AnyView::new(view! {
                column(class = "mail-contact-card") {
                    text(class = "mail-contact-card-title") {{text("mail-contacts-groups-section")}}
                    row(class = "mail-contact-chips") {{chips}}
                }
            })
        });

        AnyView::new(view! {
            column(class = "mail-contact-hero") {
                row(class = "mail-contact-hero-top") {
                    box(class = "mail-contact-avatar-lg", a11y:hidden = true) {
                        text {{initial}}
                    }
                    column(class = "mail-contact-hero-meta") {
                        text(class = "mail-contact-hero-name", a11y:role = Role::Heading) {{name}}
                        text(class = "mail-contact-hero-sub") {{subtitle}}
                    }
                }
                row(class = "mail-contact-actions") {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::Send,
                        disabled = !can_compose,
                        on:click = move |_| self.compose_to(mail, primary_to.clone()),
                    ) {{text("mail-contacts-compose")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        icon = IconName::Pencil,
                        disabled = busy,
                        on:click = move |_| {
                            let emails = edit_person
                                .addresses
                                .iter()
                                .map(|a| a.email.as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                            self.edit(
                                Edit::Person(Some((edit_person.id.clone(), edit_person.revision))),
                                edit_person.name.clone(),
                                emails,
                                vec![],
                            );
                        },
                    ) {{text("mail-contacts-edit")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Ghost,
                        icon = IconName::Trash,
                        disabled = busy,
                        on:click = move |_| self.removing.set(true),
                    ) {{text("mail-contacts-delete")}}
                }
                {move || self.removing.get().then(|| {
                    let prompt = delete_prompt.clone();
                    let id = del_id.clone();
                    view! {
                        row(class = "mail-contact-delete-bar") {
                            text(class = "mail-contact-delete-text") {{prompt}}
                            row(class = "mail-contacts-controls") {
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Destructive,
                                    disabled = busy,
                                    on:click = move |_| self.remove_entry(mail, Kind::Person, id.clone(), del_rev),
                                ) {{text("mail-contacts-confirm-delete")}}
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    on:click = move |_| self.removing.set(false),
                                ) {{text("mail-file-cancel")}}
                            }
                        }
                    }.into_view()
                })}
            }
            column(class = "mail-contact-card") {
                text(class = "mail-contact-card-title") {{text("mail-contacts-email-section")}}
                column(class = "mail-contact-card-list") {{address_rows}}
            }
            {group_section}
        })
    }

    fn group_detail(self, mail: Mailbox) -> AnyView {
        let Some(group) = self.active_group() else {
            return self.empty_state(
                IconName::Users,
                text("mail-contacts-select-hint"),
                Some(AnyView::new(view! {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::Plus,
                        on:click = move |_| self.edit(Edit::Group(None), String::new(), String::new(), vec![]),
                    ) {{text("mail-contacts-new-group")}}
                })),
            );
        };
        let dir = self.directory.get();
        let resolved = dir.group(&group.members);
        let name = group.name.clone();
        let delete_prompt = t_untracked!("mail-contacts-delete-prompt", name = name.clone());
        let subtitle = format!(
            "{} · {}",
            text("mail-contacts-group"),
            t_untracked!("mail-contacts-count-members", count = resolved.len())
        );
        let group_to = resolved
            .iter()
            .map(ContactMailbox::display)
            .collect::<Vec<_>>()
            .join(", ");
        let can_compose = !group_to.is_empty();
        let edit_group = group.clone();
        let del_id = group.id.clone();
        let del_rev = group.revision;
        let busy = Signal::derive_local(move || self.busy.get());

        let member_rows: Vec<AnyView> = if resolved.is_empty() {
            vec![AnyView::new(view! {
                text(class = "mail-compose-hint") {{text("mail-contacts-no-members")}}
            })]
        } else {
            resolved
                .iter()
                .map(|member| {
                    let initial = avatar_initial(if member.name.is_empty() {
                        &member.email
                    } else {
                        &member.name
                    });
                    let display_name = member.name.clone();
                    let email = member.email.clone();
                    let copy_val = member.email.clone();
                    AnyView::new(view! {
                        row(class = "mail-contact-address-row") {
                            box(class = "mail-contact-avatar-sm", a11y:hidden = true) {
                                text {{initial}}
                            }
                            column(class = "mail-contact-row-body") {
                                text(class = "mail-contact-row-name") {{display_name}}
                                text(class = "mail-contact-row-sub") {{email}}
                            }
                            IconButton(
                                icon = IconName::Copy,
                                label = text("mail-contacts-copy"),
                                on:click = move |_| clipboard::copy(copy_val.clone(), mail.status),
                            )
                        }
                    })
                })
                .collect()
        };

        AnyView::new(view! {
            column(class = "mail-contact-hero") {
                row(class = "mail-contact-hero-top") {
                    box(class = "mail-contact-avatar-lg", a11y:hidden = true) {
                        Icon(name = IconName::Users, size = 24.0) {}
                    }
                    column(class = "mail-contact-hero-meta") {
                        text(class = "mail-contact-hero-name", a11y:role = Role::Heading) {{name}}
                        text(class = "mail-contact-hero-sub") {{subtitle}}
                    }
                }
                row(class = "mail-contact-actions") {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::Send,
                        disabled = !can_compose,
                        on:click = move |_| self.compose_to(mail, group_to.clone()),
                    ) {{text("mail-contacts-compose-group")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        icon = IconName::Pencil,
                        disabled = busy,
                        on:click = move |_| {
                            self.edit(
                                Edit::Group(Some((edit_group.id.clone(), edit_group.revision))),
                                edit_group.name.clone(),
                                String::new(),
                                edit_group.members.clone(),
                            );
                        },
                    ) {{text("mail-contacts-edit")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Ghost,
                        icon = IconName::Trash,
                        disabled = busy,
                        on:click = move |_| self.removing.set(true),
                    ) {{text("mail-contacts-delete")}}
                }
                {move || self.removing.get().then(|| {
                    let prompt = delete_prompt.clone();
                    let id = del_id.clone();
                    view! {
                        row(class = "mail-contact-delete-bar") {
                            text(class = "mail-contact-delete-text") {{prompt}}
                            row(class = "mail-contacts-controls") {
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Destructive,
                                    disabled = busy,
                                    on:click = move |_| self.remove_entry(mail, Kind::Group, id.clone(), del_rev),
                                ) {{text("mail-contacts-confirm-delete")}}
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    on:click = move |_| self.removing.set(false),
                                ) {{text("mail-file-cancel")}}
                            }
                        }
                    }.into_view()
                })}
            }
            column(class = "mail-contact-card") {
                text(class = "mail-contact-card-title") {{text("mail-contacts-members-section")}}
                column(class = "mail-contact-card-list") {{member_rows}}
            }
        })
    }

    fn recent_view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            scroll(class = "mail-contacts-single") {
                column(class = "mail-contacts-single-inner") {
                    row(class = "mail-contacts-toolbar") {
                        InputField(
                            label = text("mail-contacts-search"),
                            placeholder = text("mail-contacts-search"),
                            compact = true,
                            value = binding(self.filter),
                        ) {}
                    }
                    row(class = "mail-contacts-meta-bar") {
                        text(class = "mail-contacts-hint-copy") {{text("mail-contacts-recent-hint")}}
                        text(class = "mail-contacts-count") {{move || {
                            let dir = self.directory.get();
                            let count = dir
                                .recent
                                .iter()
                                .filter(|email| !dir.hidden.contains(&email_key(email)))
                                .count();
                            t_untracked!("mail-contacts-count-recent", count = count)
                        }}}
                    }
                    {move || {
                        let dir = self.directory.get();
                        let term = self.filter.get().trim().to_lowercase();
                        let limit = self.limit.get();
                        let matched: Vec<&String> = dir
                            .recent
                            .iter()
                            .filter(|email| {
                                !dir.hidden.contains(&email_key(email))
                                    && (term.is_empty() || email.to_lowercase().contains(&term))
                            })
                            .collect();
                        if matched.is_empty() {
                            return self.empty_state(IconName::Clock, text("mail-contacts-empty"), None);
                        }
                        let mut rows: Vec<AnyView> = matched
                            .iter()
                            .take(limit)
                            .map(|email| {
                                let email_str = (*email).clone();
                                let initial = avatar_initial(&email_str);
                                let compose_addr = email_str.clone();
                                let save_email = email_str.clone();
                                let suggested_name = email_str
                                    .split('@')
                                    .next()
                                    .unwrap_or("")
                                    .replace(['.', '_', '-'], " ");
                                let hide_key = email_key(&email_str);
                                AnyView::new(view! {
                                    row(class = "mail-contact-address-row") {
                                        box(class = "mail-contact-avatar-sm", a11y:hidden = true) {
                                            text {{initial}}
                                        }
                                        text(class = "mail-contact-address-value") {{email_str}}
                                        row(class = "mail-contact-address-actions") {
                                            IconButton(
                                                icon = IconName::Send,
                                                label = text("mail-contacts-compose"),
                                                on:click = move |_| self.compose_to(mail, compose_addr.clone()),
                                            )
                                            Button(
                                                size = ButtonSize::Sm,
                                                variant = ButtonVariant::Outline,
                                                icon = IconName::Plus,
                                                on:click = move |_| {
                                                    self.switch(Tab::People);
                                                    self.edit(
                                                        Edit::Person(None),
                                                        suggested_name.clone(),
                                                        save_email.clone(),
                                                        vec![],
                                                    );
                                                },
                                            ) {{text("mail-contacts-save-as")}}
                                            Button(
                                                size = ButtonSize::Sm,
                                                variant = ButtonVariant::Ghost,
                                                on:click = move |_| self.hide(mail, hide_key.clone()),
                                            ) {{text("mail-contacts-hide")}}
                                        }
                                    }
                                })
                            })
                            .collect();
                        if matched.len() > limit {
                            rows.push(self.more());
                        }
                        AnyView::new(view! {
                            column(class = "mail-contact-card") {
                                column(class = "mail-contact-card-list") {{rows}}
                            }
                        })
                    }}
                }
            }
        })
    }

    fn hidden_view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            scroll(class = "mail-contacts-single") {
                column(class = "mail-contacts-single-inner") {
                    row(class = "mail-contacts-toolbar") {
                        InputField(
                            label = text("mail-contacts-search"),
                            placeholder = text("mail-contacts-search"),
                            compact = true,
                            value = binding(self.filter),
                        ) {}
                    }
                    row(class = "mail-contacts-meta-bar") {
                        text(class = "mail-contacts-hint-copy") {{text("mail-contacts-hidden-hint")}}
                        text(class = "mail-contacts-count") {{move || {
                            let count = self.directory.get().hidden.len();
                            t_untracked!("mail-contacts-count-hidden", count = count)
                        }}}
                    }
                    {move || {
                        let dir = self.directory.get();
                        let term = self.filter.get().trim().to_lowercase();
                        let limit = self.limit.get();
                        let mut keys: Vec<(String, String, bool)> = dir
                            .hidden
                            .iter()
                            .map(|key| {
                                if let Some(email) = key.strip_prefix("email:") {
                                    (key.clone(), email.to_owned(), false)
                                } else if let Some(group) = dir
                                    .catalogue
                                    .groups
                                    .iter()
                                    .find(|g| group_key(&g.id) == *key)
                                {
                                    (key.clone(), group.name.clone(), true)
                                } else {
                                    (key.clone(), key.clone(), false)
                                }
                            })
                            .filter(|(_, label, _)| term.is_empty() || label.to_lowercase().contains(&term))
                            .collect();
                        keys.sort_by_cached_key(|a| a.1.to_lowercase());
                        if keys.is_empty() {
                            return self.empty_state(IconName::Eye, text("mail-contacts-empty"), None);
                        }
                        let mut rows: Vec<AnyView> = keys
                            .iter()
                            .take(limit)
                            .map(|(key, label, is_group)| {
                                let k = key.clone();
                                let display = label.clone();
                                let initial = avatar_initial(&display);
                                let icon_badge = if *is_group {
                                    AnyView::new(view! {
                                        box(class = "mail-contact-avatar-sm", a11y:hidden = true) {
                                            Icon(name = IconName::Users, size = 14.0) {}
                                        }
                                    })
                                } else {
                                    AnyView::new(view! {
                                        box(class = "mail-contact-avatar-sm", a11y:hidden = true) {
                                            text {{initial}}
                                        }
                                    })
                                };
                                AnyView::new(view! {
                                    row(class = "mail-contact-address-row") {
                                        {icon_badge}
                                        text(class = "mail-contact-address-value") {{display}}
                                        Button(
                                            size = ButtonSize::Sm,
                                            variant = ButtonVariant::Outline,
                                            icon = IconName::RotateCcw,
                                            on:click = move |_| {
                                                let owner = contacts::scope(&mail.account.get_value());
                                                let unhide_key = k.clone();
                                                self.change(mail, move |db| {
                                                    db.unhide(&owner, &unhide_key)?;
                                                    Ok(None)
                                                });
                                            },
                                        ) {{text("mail-contacts-unhide")}}
                                    }
                                })
                            })
                            .collect();
                        if keys.len() > limit {
                            rows.push(self.more());
                        }
                        AnyView::new(view! {
                            column(class = "mail-contact-card") {
                                column(class = "mail-contact-card-list") {{rows}}
                            }
                        })
                    }}
                }
            }
        })
    }

    pub(super) fn more(self) -> AnyView {
        AnyView::new(view! {
            Button(
                size = ButtonSize::Sm,
                variant = ButtonVariant::Ghost,
                on:click = move |_| self.limit.update(|n| *n += 50),
            ) {{text("mail-contacts-more")}}
        })
    }

    pub(super) fn empty_state(
        self,
        icon: IconName,
        message: String,
        action: Option<AnyView>,
    ) -> AnyView {
        AnyView::new(view! {
            column(class = "mail-contacts-empty") {
                box(class = "mail-contacts-empty-icon", a11y:hidden = true) {
                    Icon(name = icon, size = 22.0) {}
                }
                text(class = "mail-contacts-empty-text") {{message}}
                {action}
            }
        })
    }

    fn editor_card(self, mail: Mailbox, edit: Edit) -> AnyView {
        let person = matches!(edit, Edit::Person(_));
        let existing = matches!(edit, Edit::Person(Some(_)) | Edit::Group(Some(_)));
        let title = match (person, existing) {
            (true, false) => text("mail-contacts-new-person"),
            (true, true) => text("mail-contacts-edit-person"),
            (false, false) => text("mail-contacts-new-group"),
            (false, true) => text("mail-contacts-edit-group"),
        };
        let busy = Signal::derive_local(move || self.busy.get());
        let emails = NodeRef::new();
        let emails_label = NodeRef::new();
        let details = if person {
            AnyView::new(view! {
                column(class = "mail-contact-field-group") {
                    FieldLabel(node_ref = emails_label, on:click = move |_| emails.focus()) {
                        {text("mail-contacts-emails")}
                    }
                    TextareaField(
                        node_ref = emails,
                        labelled_by = emails_label,
                        label = text("mail-contacts-emails"),
                        class = "mail-contacts-emails",
                        value = binding(self.emails),
                    )
                }
            })
        } else {
            self.member_picker()
        };
        AnyView::new(view! {
            column(class = "mail-contact-card mail-contact-editor-card") {
                row(class = "mail-contact-editor-head") {
                    text(class = "mail-contact-editor-title", a11y:role = Role::Heading) {{title}}
                }
                column(class = "mail-contacts-inner") {
                    LabeledInput(label = text("mail-contacts-name"), value = binding(self.name)) {}
                    {details}
                }
                row(class = "mail-contact-editor-footer") {
                    row(class = "mail-contacts-controls") {
                        Button(
                            size = ButtonSize::Sm,
                            disabled = busy,
                            on:click = move |_| self.save(mail, false),
                        ) {{text("mail-contacts-save")}}
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Outline,
                            disabled = busy,
                            on:click = move |_| {
                                self.editing.set(None);
                                self.removing.set(false);
                                self.notice.set(String::new());
                            },
                        ) {{text("mail-file-cancel")}}
                    }
                    {existing.then(|| AnyView::new(view! {
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Ghost,
                            icon = IconName::Trash,
                            disabled = busy,
                            on:click = move |_| self.removing.set(true),
                        ) {{text("mail-contacts-delete")}}
                    }))}
                }
                {move || self.removing.get().then(|| {
                    let prompt = t_untracked!("mail-contacts-delete-prompt", name = self.name.get());
                    view! {
                        row(class = "mail-contact-delete-bar") {
                            text(class = "mail-contact-delete-text") {{prompt}}
                            row(class = "mail-contacts-controls") {
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Destructive,
                                    disabled = busy,
                                    on:click = move |_| self.save(mail, true),
                                ) {{text("mail-contacts-confirm-delete")}}
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    on:click = move |_| self.removing.set(false),
                                ) {{text("mail-file-cancel")}}
                            }
                        }
                    }.into_view()
                })}
            }
        })
    }

    fn member_picker(self) -> AnyView {
        AnyView::new(view! {
            column(class = "mail-contact-field-group") {
                row(class = "mail-contacts-meta-bar") {
                    text(class = "mail-contact-card-title") {{text("mail-contacts-members-section")}}
                    text(class = "mail-contacts-count") {{move || {
                        t_untracked!(
                            "mail-contacts-selected-members",
                            count = self.members.with(Vec::len)
                        )
                    }}}
                }
                InputField(
                    label = text("mail-contacts-members"),
                    placeholder = text("mail-contacts-members"),
                    value = binding(self.member_filter),
                    compact = true,
                ) {}
                scroll(class = "mail-contacts-scroll") {
                    column(class = "mail-contact-card-list") {
                        {move || {
                            let query = self.member_filter.get().trim().to_lowercase();
                            let directory = self.directory.get();
                            let limit = self.limit.get();
                            let mut rows = vec![];
                            for p in &directory.catalogue.people {
                                for a in &p.addresses {
                                    let hay = format!("{} {}", p.name, a.email).to_lowercase();
                                    if !query.is_empty() && !hay.contains(&query) {
                                        continue;
                                    }
                                    if rows.len() == limit {
                                        rows.push(self.more());
                                        return rows;
                                    }
                                    let id = a.id.clone();
                                    let check_id = id.clone();
                                    let icon_id = id.clone();
                                    let key_id = id.clone();
                                    let name = p.name.clone();
                                    let email = a.email.clone();
                                    let a11y_label = format!("{name} <{email}>");
                                    let toggle = move |target: &str| {
                                        self.members.update(|items| {
                                            if let Some(i) = items.iter().position(|v| v == target) {
                                                items.remove(i);
                                            } else {
                                                items.push(target.to_owned());
                                            }
                                        });
                                    };
                                    rows.push(AnyView::new(view! {
                                        control(
                                            class = "mail-contact-member-row",
                                            tabindex = Focus::Sequential,
                                            a11y:role = Role::CheckBox,
                                            a11y:label = a11y_label,
                                            on:click = move |_| toggle(&id),
                                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                                activate_on_key(ev, || toggle(&key_id));
                                            },
                                        ) {
                                            box(
                                                class = "mail-row-checkbox",
                                                attr:data-checked = move || {
                                                    self.members
                                                        .with(|m| m.contains(&check_id))
                                                        .then(|| String::from("true"))
                                                },
                                                a11y:hidden = true,
                                            ) {
                                                {move || {
                                                    self.members
                                                        .with(|m| m.contains(&icon_id))
                                                        .then(|| view! { Icon(name = IconName::Check, size = 11.0) {} }.into_view())
                                                }}
                                            }
                                            column(class = "mail-contact-row-body") {
                                                text(class = "mail-contact-row-name") {{name}}
                                                text(class = "mail-contact-row-sub") {{email}}
                                            }
                                        }
                                    }));
                                }
                            }
                            if rows.is_empty() {
                                rows.push(self.empty_state(
                                    IconName::Users,
                                    text("mail-contacts-empty"),
                                    None,
                                ));
                            }
                            rows
                        }}
                    }
                }
            }
        })
    }
}
