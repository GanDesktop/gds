//! Application commands shared by the mailbox menu and the subpage overflow.
use super::Mailbox;
use crate::pages::mailbox::{desktop, extensions};
use gds::{
    app::Gds,
    appearance::theme::Mode,
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        about::Application,
        button::ApplicationMenuButtonProps,
        menu::{AnchoredMenuProps, MenuEntry, MenuIcon, MenuModel, render_entries},
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback};
use zgui_ui_primitives::{Align, Placement, Side};

fn after_close(
    open: RwSignal<bool, LocalStorage>,
    action: impl Fn() + 'static,
) -> UnsyncCallback<()> {
    UnsyncCallback::new(move |_| {
        open.set(false);
        action();
    })
}

impl Mailbox {
    pub(super) fn app_menu(self, about: RwSignal<bool, LocalStorage>, compact: bool) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut model = MenuModel::new();
            if self.subpage().is_none() {
                model.item(
                    text("mail-migration-title"),
                    Some(IconName::FolderInput),
                    None,
                    false,
                    false,
                    after_close(open, move || {
                        self.migration.show(self);
                    }),
                );
                model.item(
                    text("mail-open-eml"),
                    Some(IconName::FolderOpen),
                    None,
                    false,
                    false,
                    after_close(open, move || {
                        self.open_eml();
                    }),
                );
                model.item(
                    text("mail-sync-tasks"),
                    Some(IconName::RefreshCw),
                    None,
                    false,
                    false,
                    after_close(open, move || {
                        self.sync.show();
                    }),
                );
                model.separator();
            }
            model.item(
                text("mail-settings-title"),
                Some(IconName::Settings),
                gds::ui::Shortcut::parse("Ctrl+,"),
                false,
                false,
                after_close(open, move || {
                    self.workspace.show(self);
                }),
            );
            model.item(
                text("mail-help-title"),
                Some(IconName::BookOpen),
                None,
                false,
                false,
                after_close(open, move || {
                    self.guide.show(self, None);
                }),
            );
            if self.subpage().is_none() {
                model.separator();
                model.item(
                    text("mail-ext-title"),
                    None,
                    None,
                    false,
                    false,
                    after_close(open, move || {
                        extensions::show(self, None);
                    }),
                );
                let mut organization = MenuModel::new();
                self.organize.app_entries(self, &mut organization, open);
                organization.separator();
                organization.item(
                    text("mail-subscriptions"),
                    Some(IconName::FolderOpen),
                    None,
                    !self.account.with_value(|a| a.has_incoming()),
                    false,
                    after_close(open, move || {
                        self.folder_tools.show();
                    }),
                );
                model.push(MenuEntry::Submenu {
                    label: text("mail-menu-organization"),
                    icon: Some(MenuIcon::from(IconName::Folder)),
                    entries: organization.entries,
                });
                model.item(
                    text("mail-diag-title"),
                    None,
                    None,
                    false,
                    false,
                    after_close(open, move || {
                        self.diagnostics.show();
                    }),
                );
                let mut storage = MenuModel::new();
                storage.item(
                    text("mail-storage-title"),
                    None,
                    None,
                    false,
                    false,
                    after_close(open, move || {
                        self.storage.show(self);
                    }),
                );
                storage.item(
                    text("mail-download-title"),
                    None,
                    None,
                    !self.account.with_value(|a| a.has_incoming()),
                    false,
                    after_close(open, move || {
                        self.downloads.show(self);
                    }),
                );
                storage.item(
                    text("mail-evict-title"),
                    None,
                    None,
                    self.folder.epoch.get().is_none() || self.draft.visible.get(),
                    false,
                    after_close(open, move || {
                        self.folder_tools
                            .confirm_eviction(self.folder.active.get_untracked());
                    }),
                );
                model.push(MenuEntry::Submenu {
                    label: text("mail-menu-maintenance"),
                    icon: Some(MenuIcon::from(IconName::Archive)),
                    entries: storage.entries,
                });
                model.separator();
            }
            let dark = Gds::current().appearance().theme().mode() == Mode::Dark;
            model.item(
                text(if dark { "mail-light" } else { "mail-dark" }),
                Some(IconName::Palette),
                None,
                false,
                false,
                after_close(open, move || {
                    self.toggle_theme();
                }),
            );
            model.separator();
            model.item(
                text("mail-about"),
                Some(IconName::Info),
                None,
                false,
                false,
                after_close(open, move || {
                    about.set(true);
                }),
            );
            if let Some(host) = zgui::reactive::use_local_context::<desktop::Host>() {
                model.item(
                    text("mail-work-quit"),
                    None,
                    gds::ui::Shortcut::parse("Ctrl+Q"),
                    false,
                    false,
                    after_close(open, move || {
                        if let Err(error) = host.quit() {
                            self.status.set(error.to_string());
                        }
                    }),
                );
            }
            render_entries(model.entries)
        };
        AnyView::new(view! {
            box {
                {if compact {
                    AnyView::new(view! {
                        IconButton(node_ref=anchor, icon=IconName::Ellipsis, label=text("mail-app-menu"),
                            active=Signal::derive_local(move || open.get()), on:click=move |_|open.update(|v| *v = !*v))
                    })
                } else {
                    AnyView::new(view! {
                        ApplicationMenuButton(node_ref=anchor, application=Application::try_cargo("gds-mail"),
                            label=text("mail-app-menu"), active=Signal::derive_local(move || open.get()),
                            on:click=move |_|open.update(|v| *v = !*v)) {}
                    })
                }}
                AnchoredMenu(anchor = anchor, open = open, placement = Placement::new(Side::Bottom, if compact { Align::End } else { Align::Start })) {{entries}}
            }
        })
    }
}
