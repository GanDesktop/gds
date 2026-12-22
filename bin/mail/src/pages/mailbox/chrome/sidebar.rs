//! Two-slot GDS sidebar:
//! - `SideBarHeader`: account quick-switcher (hot switch without losing spatial grounding).
//! - `SideBarContent`: 100% pure L1 workspace views (Account folders, On this device, Library, Saved searches).
//!
//! The Contacts entry lives in the window's bottom `FrameFooter` (`sidebar_status`) aligned with the status bar.
use super::Mailbox;
use crate::{
    entities::accounts::Profile,
    features::{accounts, transport::Account},
    widgets::folder_navigation::FolderNavigationProps,
};
use gds::{
    i18n::text_untracked as text,
    ui::{
        AvatarProps, AvatarSize, IconName, IconProps, NavItemProps,
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        sidebar::{
            SideBarContentProps, SideBarHeaderProps, SideBarProps, SideBarSectionContentProps,
            SideBarSectionHeaderProps, SideBarSectionProps, SideBarSectionTitleProps,
            SidebarPresentation,
        },
        tooltip::HintTooltipProps,
    },
};
use std::{collections::HashSet, sync::Arc};
use zgui::{prelude::*, reactive::UnsyncCallback};
use zgui_ui_primitives::{Align, Placement, Side};

impl Mailbox {
    pub(in crate::pages::mailbox) fn is_mail_folder(self) -> bool {
        !self.archive.active(self)
            && !self.conversations.is_open()
            && self.subpage().is_none()
            && !self.search.is_open()
            && !self.draft.visible.get()
    }

    fn account_switcher(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
        incoming: bool,
        local: bool,
    ) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let saved_accounts = RwSignal::new_local(Vec::<Profile>::new());
        let reload_accounts = move || {
            self.tasks.run_blocking(
                "List accounts for switcher",
                || accounts::registry()?.list(),
                move |res| {
                    if let Ok(list) = res {
                        let _ = saved_accounts.try_set(list);
                    }
                },
            );
        };
        if !local {
            reload_accounts();
        }
        let identity = self.account_label();
        let provider = text(self.account.with_value(|a| a.provider_key(local)));
        let initial = identity
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "M".to_owned());
        let active_id = self.account.with_value(|a| match a {
            Account::Saved(p) => Some(p.id),
            _ => None,
        });
        let entries = move || {
            let mut model = MenuModel::new();
            let list = saved_accounts.get();
            if incoming && !local && list.len() > 1 {
                model.item(
                    text("mail-account-all-unified"),
                    Some(IconName::LayersArrowDown),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.search.unified(self);
                    }),
                );
                model.separator();
            }
            for profile in list {
                let is_current = active_id == Some(profile.id);
                let name = if !profile.settings.name.is_empty() {
                    profile.settings.name.clone()
                } else {
                    profile.settings.from.clone()
                };
                let label = format!(
                    "{name} · {}",
                    text(profile.settings.service_kind().label_key())
                );
                let target = profile.clone();
                model.item(
                    label,
                    Some(if is_current {
                        IconName::Check
                    } else {
                        IconName::User
                    }),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        if !is_current {
                            self.profiles
                                .activate(Account::Saved(Arc::new(target.clone())));
                        }
                    }),
                );
            }
            if !model.entries.is_empty() {
                model.separator();
            }
            model.item(
                text("mail-account-add"),
                Some(IconName::Plus),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.workspace.show_accounts(self, true);
                }),
            );
            model.item(
                text("mail-account-manage"),
                Some(IconName::Settings),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.workspace.show_accounts(self, false);
                }),
            );
            render_entries(model.entries)
        };
        let label_for_a11y = format!("{} · {identity} ({provider})", text("mail-account-switch"));
        let collapsed = Signal::derive_local(move || presentation.get().is_collapsed());
        AnyView::new(view! {
            SideBarHeader(class = "mail-sidebar-account-header") {
                HintTooltip(text = Signal::stored_local(label_for_a11y.clone())) {
                    control(
                        node_ref = anchor,
                        class = "mail-account-switcher",
                        class:mail-account-switcher-rail = move || collapsed.get(),
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:label = label_for_a11y,
                        a11y:expanded = move || open.get(),
                        on:click = move |_| {
                            if !open.get_untracked() && !local {
                                reload_accounts();
                            }
                            open.update(|v| *v = !*v);
                        },
                        on:key_down = move |event: &mut EventCx<'_, events::KeyDown>| {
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
                                if !open.get_untracked() && !local {
                                    reload_accounts();
                                }
                                open.update(|v| *v = !*v);
                            }
                        },
                    ) {
                        Avatar(
                            size = AvatarSize::Sm,
                            fallback = initial.clone(),
                            class = "mail-account-avatar",
                            a11y:hidden = true,
                        ) {}
                        {move || (!collapsed.get()).then(|| view! {
                            column(class = "mail-account-meta") {
                                text(class = "mail-account-name") {{identity.clone()}}
                                text(class = "mail-account-provider") {{provider.clone()}}
                            }
                        }.into_view())}
                        {move || (!collapsed.get()).then(|| view! {
                            box(
                                class = "mail-chevron-rot",
                                attr:data-open = move || open.get().then(|| String::from("true")),
                            ) {
                                Icon(name = IconName::ChevronDown, size = 14.0)
                            }
                        }.into_view())}
                    }
                }
                AnchoredMenu(
                    anchor = anchor,
                    open = open,
                    placement = Placement::new(Side::Bottom, Align::Start),
                ) {{entries}}
            }
        })
    }

    /// Bottom-left Contacts trigger placed in `FrameFooter(sidebar_status)` so it aligns
    /// horizontally with the bottom status bar and vertically with the sidebar rail.
    pub(super) fn contacts_footer_button(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
    ) -> AnyView {
        let label = text("mail-contacts");
        let collapsed = Signal::derive_local(move || presentation.get().is_collapsed());
        AnyView::new(view! {
            HintTooltip(text = Signal::stored_local(label.clone())) {
                control(
                    class = "mail-footer-contacts",
                    class:mail-footer-contacts-rail = move || collapsed.get(),
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:label = label.clone(),
                    on:click = move |_| self.contacts.show(self),
                    on:key_down = move |event: &mut EventCx<'_, events::KeyDown>| {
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
                            self.contacts.show(self);
                        }
                    },
                ) {
                    Icon(name = IconName::Users, size = 18.0) {}
                    {move || (!collapsed.get()).then(|| view! {
                        text(
                            class = "mail-footer-contacts-label",
                            style:opacity = move || Some(format!("{:.3}", presentation.get().label_opacity())),
                        ) {{label.clone()}}
                    }.into_view())}
                }
            }
        })
    }

    pub(super) fn folders(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
        local: bool,
        folded: RwSignal<HashSet<String>, LocalStorage>,
    ) -> AnyView {
        let incoming = self.account.with_value(|a| a.has_incoming());
        let inbox_name = Signal::derive_local(move || {
            text(if local && self.folder.epoch.get().is_none() {
                "mail-local-files"
            } else if !incoming && !local {
                "mail-nav-home"
            } else {
                "mail-folder"
            })
        });
        let compose_active =
            move || self.subpage().is_none() && self.draft.visible.get() && !self.search.is_open();
        let close_locations = move || {
            self.conversations.close();
            self.close_subpage();
            self.search.leave();
            self.archive.close();
        };
        let nav = |key: &'static str, icon: IconName, selected, action| {
            AnyView::new(view! {
                NavItem(
                    selected = selected,
                    tooltip = text(key),
                    a11y:label = text(key),
                    icon = AnyView::new(view! { Icon(name = icon, size = 18.) }),
                    label = AnyView::new(text(key)),
                    on_click = action,
                ) {}
            })
        };
        AnyView::new(view! {
            SideBar(presentation = presentation, label = text("mail-sidebar-mailboxes")) {
                {self.account_switcher(presentation, incoming, local)}
                SideBarContent(class = "mail-folders") {
                    SideBarSection {
                        SideBarSectionContent {
                            {if incoming && !local {
                                AnyView::new(view! { FolderNavigation(
                                    catalog = self.folder.available,
                                    folded = folded,
                                    presentation = presentation,
                                    active = Signal::derive_local(move || self.is_mail_folder().then(|| self.folder.active.get())),
                                    on_select = UnsyncCallback::new(move |path| self.switch_folder(path)),
                                ) })
                            } else {
                                AnyView::new(view! { NavItem(
                                    selected = Signal::derive_local(move || self.is_mail_folder() && self.folder.active.with(|f| f == "INBOX")),
                                    tooltip = inbox_name,
                                    a11y:label = move || inbox_name.get(),
                                    icon = AnyView::new(view! { Icon(name = if incoming || local { IconName::FolderDown } else { IconName::House }, size = 18.) }),
                                    label = AnyView::new(move || inbox_name.get()),
                                    on_click = UnsyncCallback::new(move |_| self.switch_folder("INBOX".into())),
                                ) {} })
                            }}
                        }
                    }
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-device-folders")}} }
                        SideBarSectionContent {
                            {nav(
                                "mail-drafts",
                                IconName::FilePen,
                                Signal::derive_local(move || compose_active() && !self.draft.queue.open.get()),
                                UnsyncCallback::new(move |_| {
                                    close_locations();
                                    self.draft.open_folder();
                                }),
                            )}
                            {nav(
                                "mail-outbox",
                                IconName::Send,
                                Signal::derive_local(move || compose_active() && self.draft.queue.open.get()),
                                UnsyncCallback::new(move |_| {
                                    close_locations();
                                    self.draft.queue.show(self);
                                }),
                            )}
                            {nav(
                                "mail-local-title",
                                IconName::Archive,
                                Signal::derive_local(move || self.subpage().is_none() && self.archive.active(self)),
                                UnsyncCallback::new(move |_| self.archive.show(self)),
                            )}
                        }
                    }
                    {(incoming && !local).then(|| view! {
                        SideBarSection {
                            SideBarSectionHeader { SideBarSectionTitle {{text("mail-nav-library")}} }
                            SideBarSectionContent {
                                {nav(
                                    "mail-unified",
                                    IconName::LayersArrowDown,
                                    Signal::derive_local(move || self.subpage().is_none() && self.search.is_unified()),
                                    UnsyncCallback::new(move |_| self.search.unified(self)),
                                )}
                                {nav(
                                    "mail-watched-entry",
                                    IconName::Star,
                                    Signal::derive_local(move || self.subpage().is_none() && self.conversations.in_watched()),
                                    UnsyncCallback::new(move |_| self.conversations.show_watched(self)),
                                )}
                                {nav(
                                    "mail-reminder-title",
                                    IconName::Clock,
                                    Signal::stored_local(false),
                                    UnsyncCallback::new(move |_| self.reminders.show(self)),
                                )}
                            }
                        }
                    }.into_view())}
                    {self.search.library.sidebar(self)}
                }
            }
        })
    }
}
