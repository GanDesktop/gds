//! Mailbox navigation and the current account live in the shared GDS sidebar.
use super::Mailbox;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps, NavItemProps,
        button::ButtonProps,
        sidebar::{
            SideBarContentProps, SideBarFooterProps, SideBarHeaderProps, SideBarProps,
            SideBarSectionContentProps, SideBarSectionHeaderProps, SideBarSectionProps,
            SideBarSectionTitleProps, SidebarPresentation,
        },
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback};

impl Mailbox {
    fn is_mail_folder(self) -> bool {
        !self.archive.active(self)
            && !self.conversations.is_open()
            && !self.profiles.open.get()
            && !self.search.is_open()
            && !self.draft.visible.get()
    }

    fn server_folders(self) -> AnyView {
        AnyView::new(move || {
            let folders = self
                .folders
                .get()
                .into_iter()
                .filter(|f| !f.name.eq_ignore_ascii_case("INBOX"))
                .collect::<Vec<_>>();
            if folders.is_empty() {
                return AnyView::new(());
            }
            AnyView::new(view! {
                SideBarSection {
                    SideBarSectionHeader { SideBarSectionTitle {{text("mail-folders")}} }
                    SideBarSectionContent {
                        {folders.into_iter().map(|folder| {
                            let name = folder.name;
                            let selected = name.clone();
                            let target = name.clone();
                            let accessible = name.clone();
                            let icon = folder.flags.iter().find_map(|flag| match flag.to_ascii_lowercase().as_str() {
                                "\\sent" => Some(IconName::Send),
                                "\\archive" | "\\all" => Some(IconName::Archive),
                                "\\drafts" => Some(IconName::FilePen),
                                "\\junk" => Some(IconName::Shield),
                                "\\trash" => Some(IconName::Trash),
                                "\\flagged" => Some(IconName::Star),
                                _ => None,
                            }).unwrap_or(IconName::Folder);
                            AnyView::new(view! {
                                NavItem(selected = Signal::derive_local(move || self.is_mail_folder() && self.active_folder.with(|f| f == &selected)),
                                    disabled = !folder.selectable, tooltip = name.clone(), a11y:label = accessible,
                                    icon = AnyView::new(view! { Icon(name = icon, size = 18.) }),
                                    label = AnyView::new(name),
                                    on_click = UnsyncCallback::new(move |_| self.switch_folder(target.clone()))) {}
                            })
                        }).collect::<Vec<_>>()}
                    }
                }
            })
        })
    }

    pub(super) fn folders(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
        local: bool,
    ) -> AnyView {
        let incoming = self.account.with_value(|a| a.has_incoming());
        let inbox_name = Signal::derive_local(move || {
            text(if local && self.epoch.get().is_none() {
                "mail-local-files"
            } else if !incoming && !local {
                "mail-nav-home"
            } else {
                "mail-folder"
            })
        });
        let identity = self
            .account
            .with_value(|a| a.identity())
            .unwrap_or_else(|| text("mail-local-account"));
        let account_settings = format!("{} · {identity}", text("mail-account-settings"));
        let compose_active =
            move || self.draft.visible.get() && !self.profiles.open.get() && !self.search.is_open();
        let close_locations = move || {
            self.conversations.close();
            self.profiles.close();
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
                SideBarHeader(class = "mail-compose-slot") {
                    Button(class = "mail-compose-action", icon = IconName::Pencil,
                        tooltip = text("mail-compose"), a11y:label = text("mail-compose"),
                        on:click = move |_| self.compose_new()) {
                        {move || presentation.get().actions_visible().then(|| text("mail-compose"))}
                    }
                }
                SideBarContent(class = "mail-folders") {
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-sidebar-mailboxes")}} }
                        SideBarSectionContent {
                            NavItem(selected = Signal::derive_local(move || self.is_mail_folder() && self.active_folder.with(|f| f == "INBOX")),
                                tooltip = inbox_name, a11y:label = move || inbox_name.get(),
                                icon = AnyView::new(view! { Icon(name = if incoming || local { IconName::FolderDown } else { IconName::House }, size = 18.) }),
                                label = AnyView::new(move || inbox_name.get()),
                                on_click = UnsyncCallback::new(move |_| self.switch_folder("INBOX".into()))) {}
                            {nav("mail-drafts", IconName::FilePen, Signal::derive_local(move || compose_active() && !self.draft.queue.open.get()),
                                UnsyncCallback::new(move |_| { close_locations(); self.draft.open_folder(); }))}
                            {nav("mail-outbox", IconName::Send, Signal::derive_local(move || compose_active() && self.draft.queue.open.get()),
                                UnsyncCallback::new(move |_| { close_locations(); self.draft.queue.show(self); }))}
                        }
                    }
                    {self.server_folders()}
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-nav-library")}} }
                        SideBarSectionContent {
                            {(incoming && !local).then(|| nav("mail-unified", IconName::LayersArrowDown,
                                Signal::derive_local(move || self.search.is_unified()), UnsyncCallback::new(move |_| self.search.unified(self))))}
                            {(incoming && !local).then(|| nav("mail-watched-entry", IconName::Star,
                                Signal::derive_local(move || self.conversations.in_watched()), UnsyncCallback::new(move |_| self.conversations.show_watched(self))))}
                            {nav("mail-local-title", IconName::Archive, Signal::derive_local(move || self.archive.active(self)),
                                UnsyncCallback::new(move |_| self.archive.show(self)))}
                            {nav("mail-contacts", IconName::Users, Signal::stored_local(false),
                                UnsyncCallback::new(move |_| self.contacts.show(self)))}
                        }
                    }
                    {self.search.library.sidebar(self)}
                }
                SideBarFooter(class = "mail-sidebar-footer") {
                    NavItem(selected = Signal::derive_local(move || self.profiles.open.get()),
                        tooltip = text("mail-account-settings"), a11y:label = account_settings,
                        icon = AnyView::new(view! { Icon(name = IconName::Settings, size = 18.) }),
                        label = AnyView::new(identity),
                        details = AnyView::new(text("mail-account-settings")),
                        on_click = UnsyncCallback::new(move |_| { close_locations(); self.profiles.show(false); })) {}
                }
            }
        })
    }
}
