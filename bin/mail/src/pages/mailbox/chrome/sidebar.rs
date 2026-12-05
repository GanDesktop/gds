//! Mailbox navigation and the current account live in the shared GDS sidebar.
use super::{Mailbox, Subpage};
use crate::widgets::folder_navigation::FolderNavigationProps;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps, NavItemProps,
        sidebar::{
            SideBarContentProps, SideBarProps, SideBarSectionContentProps,
            SideBarSectionHeaderProps, SideBarSectionProps, SideBarSectionTitleProps,
            SidebarPresentation,
        },
    },
};
use std::collections::HashSet;
use zgui::{prelude::*, reactive::UnsyncCallback};

impl Mailbox {
    pub(in crate::pages::mailbox) fn is_mail_folder(self) -> bool {
        !self.archive.active(self)
            && !self.conversations.is_open()
            && self.subpage().is_none()
            && !self.search.is_open()
            && !self.draft.visible.get()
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
        let identity = self.account_label();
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
                NavItem(selected = selected, tooltip = text(key), a11y:label = text(key),
                    icon = AnyView::new(view! { Icon(name = icon, size = 18.) }),
                    label = AnyView::new(text(key)), on_click = action) {}
            })
        };
        AnyView::new(view! {
            SideBar(presentation = presentation, label = text("mail-sidebar-mailboxes")) {
                SideBarContent(class = "mail-folders") {
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{identity}} }
                        SideBarSectionContent {
                            {if incoming && !local {
                                AnyView::new(view! { FolderNavigation(
                                    catalog = self.folder.available, folded = folded, presentation = presentation,
                                    active = Signal::derive_local(move || self.is_mail_folder().then(|| self.folder.active.get())),
                                    on_select = UnsyncCallback::new(move |path| self.switch_folder(path))) })
                            } else {
                                AnyView::new(view! { NavItem(selected = Signal::derive_local(move || self.is_mail_folder() && self.folder.active.with(|f| f == "INBOX")),
                                tooltip = inbox_name, a11y:label = move || inbox_name.get(),
                                icon = AnyView::new(view! { Icon(name = if incoming || local { IconName::FolderDown } else { IconName::House }, size = 18.) }),
                                label = AnyView::new(move || inbox_name.get()),
                                on_click = UnsyncCallback::new(move |_| self.switch_folder("INBOX".into()))) {} })
                            }}
                        }
                    }
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-device-folders")}} }
                        SideBarSectionContent {
                            {nav("mail-drafts", IconName::FilePen, Signal::derive_local(move || compose_active() && !self.draft.queue.open.get()),
                                UnsyncCallback::new(move |_| { close_locations(); self.draft.open_folder(); }))}
                            {nav("mail-outbox", IconName::Send, Signal::derive_local(move || compose_active() && self.draft.queue.open.get()),
                                UnsyncCallback::new(move |_| { close_locations(); self.draft.queue.show(self); }))}
                            {nav("mail-local-title", IconName::Archive, Signal::derive_local(move || self.subpage().is_none() && self.archive.active(self)),
                                UnsyncCallback::new(move |_| self.archive.show(self)))}
                        }
                    }
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-nav-library")}} }
                        SideBarSectionContent {
                            {(incoming && !local).then(|| nav("mail-unified", IconName::LayersArrowDown,
                                Signal::derive_local(move || self.subpage().is_none() && self.search.is_unified()), UnsyncCallback::new(move |_| self.search.unified(self))))}
                            {(incoming && !local).then(|| nav("mail-watched-entry", IconName::Star,
                                Signal::derive_local(move || self.subpage().is_none() && self.conversations.in_watched()), UnsyncCallback::new(move |_| self.conversations.show_watched(self))))}
                            {(incoming && !local).then(|| nav("mail-meeting-agenda", IconName::BookOpen, Signal::stored_local(false),
                                UnsyncCallback::new(move |_|super::super::agenda::show(self))))}
                            {(incoming && !local).then(|| nav("mail-reminder-title", IconName::Clock, Signal::stored_local(false),
                                UnsyncCallback::new(move |_| self.reminders.show(self))))}

                            {nav("mail-contacts", IconName::Users, Signal::derive_local(move || self.subpage() == Some(Subpage::Contacts)),
                                UnsyncCallback::new(move |_| self.contacts.show(self)))}
                        }
                    }
                    {self.search.library.sidebar(self)}
                }
            }
        })
    }
}
