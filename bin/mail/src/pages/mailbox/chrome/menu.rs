//! Slimmed flat application menu (<= 7 items, zero scrolling, 16px semantic icons).
use super::{Mailbox, Subpage};
use crate::pages::mailbox::desktop;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, Shortcut,
        about::Application,
        button::ApplicationMenuButtonProps,
        menu::{AnchoredMenuProps, MenuModel, render_entries},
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
    pub(super) fn app_menu(self, about: RwSignal<bool, LocalStorage>) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut model = MenuModel::new();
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
                text("mail-migration-title"),
                Some(IconName::FolderInput),
                None,
                false,
                false,
                after_close(open, move || {
                    self.open_subpage(Subpage::Migration);
                }),
            );
            model.separator();
            model.item(
                text("mail-settings-title"),
                Some(IconName::Settings),
                Shortcut::parse("Ctrl+,"),
                false,
                false,
                after_close(open, move || {
                    self.workspace.show(self);
                }),
            );
            model.item(
                text("mail-help-title"),
                Some(IconName::BookOpen),
                Shortcut::parse("F1"),
                false,
                false,
                after_close(open, move || {
                    self.guide.show(self, None);
                }),
            );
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
                model.separator();
                model.item(
                    text("mail-work-quit"),
                    Some(IconName::LogOut),
                    Shortcut::parse("Ctrl+Q"),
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
                ApplicationMenuButton(
                    node_ref = anchor,
                    application = Application::try_cargo("gds-mail"),
                    label = text("mail-app-menu"),
                    active = Signal::derive_local(move || open.get()),
                    on:click = move |_| open.update(|v| *v = !*v),
                ) {}
                AnchoredMenu(
                    anchor = anchor,
                    open = open,
                    placement = Placement::new(Side::Bottom, Align::Start),
                ) {{entries}}
            }
        })
    }
}
