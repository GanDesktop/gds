use super::*;
use gds::ui::{
    IconButtonProps, IconName,
    button::ButtonSize,
    menu::{AnchoredMenuProps, MenuEntry, MenuIcon, MenuModel, render_entries},
};
use zgui::reactive::UnsyncCallback;
use zgui_ui_primitives::{Align, Placement, Side};

impl Organize {
    pub(in crate::pages::mailbox) fn menu(self, mail: Mailbox, single: bool) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut model = MenuModel::new();
            if let Some(targets) = self.targets(mail, single) {
                self.commands(mail, &mut model, targets, open);
                model.separator();
            }
            if !single {
                model.item(
                    text("mail-org-select-all"),
                    Some(IconName::ListTodo),
                    None,
                    mail.reader.messages.with(|m| m.is_empty()),
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.select_page(mail);
                    }),
                );
            }
            model.item(
                text("mail-org-history"),
                Some(IconName::Clock),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.show(Dialog::History);
                    self.refresh(mail);
                }),
            );
            render_entries(model.entries)
        };
        AnyView::new(view! {
            box{
                IconButton(node_ref=anchor,icon=IconName::Ellipsis,label=text("mail-org-actions"),size=ButtonSize::IconSm,
                    active=Signal::derive_local(move||open.get()),a11y:has_popup=zgui::vocab::HasPopup::Menu,
                    a11y:expanded=move||open.get(),on:click=move |_|open.update(|v|*v = !*v)) {}
                AnchoredMenu(anchor=anchor,open=open,placement=Placement::new(Side::Bottom,Align::End)) {{entries}}
            }
        })
    }
    pub(in crate::pages::mailbox) fn reader_menu(
        self,
        mail: Mailbox,
        model: &mut MenuModel,
        open: RwSignal<bool, LocalStorage>,
    ) {
        if let Some(targets) = self.targets(mail, true) {
            let mut commands = MenuModel::new();
            self.commands(mail, &mut commands, targets, open);
            model.push(MenuEntry::Submenu {
                label: text("mail-org-actions"),
                icon: Some(MenuIcon::from(IconName::FolderInput)),
                entries: commands.entries,
            });
        }
    }
    fn commands(
        self,
        mail: Mailbox,
        model: &mut MenuModel,
        targets: Targets,
        open: RwSignal<bool, LocalStorage>,
    ) {
        let mut item = |key, icon, disabled, destructive, run: Box<dyn Fn()>| {
            model.item(
                text(key),
                Some(icon),
                None,
                self.busy.get() || disabled,
                destructive,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    run();
                }),
            );
        };
        let label_target = targets.clone();
        item(
            "mail-label-title",
            IconName::Tag,
            false,
            false,
            Box::new(move || self.show_labels(mail, label_target.clone())),
        );
        for (key, icon, action) in [
            ("mail-org-seen", IconName::Eye, Action::Seen(true)),
            ("mail-org-unseen", IconName::Circle, Action::Seen(false)),
            ("mail-org-star", IconName::Star, Action::Star(true)),
            ("mail-org-unstar", IconName::StarOff, Action::Star(false)),
        ] {
            let t = targets.clone();
            item(
                key,
                icon,
                false,
                false,
                Box::new(move || self.submit(mail, t.clone(), action.clone())),
            );
        }
        for (key, icon, copy) in [
            ("mail-org-move", IconName::FolderInput, false),
            ("mail-org-copy", IconName::Copy, true),
        ] {
            let t = targets.clone();
            item(
                key,
                icon,
                false,
                false,
                Box::new(move || self.show(Dialog::Pick(Purpose::Move(t.clone(), copy)))),
            );
        }
        let folders = mail.folder.available.get();
        for (key, icon, role) in [
            ("mail-org-archive", IconName::Archive, Role::Archive),
            ("mail-org-junk", IconName::CircleAlert, Role::Junk),
            ("mail-org-trash", IconName::Trash, Role::Trash),
        ] {
            let t = targets.clone();
            if self.resolve(&folders, role).as_deref() != Some(&targets.folder)
                || Self::gmail_archive_here(mail, role, &targets.folder)
            {
                item(
                    key,
                    icon,
                    !self.mappings_loaded.get(),
                    false,
                    Box::new(move || self.special(mail, role, t.clone())),
                );
            }
        }
        let good = targets.clone();
        item(
            "mail-org-not-junk",
            IconName::CircleCheck,
            false,
            false,
            Box::new(move || {
                self.submit(
                    mail,
                    good.clone(),
                    crate::features::transport::junk::Verdict::Good,
                )
            }),
        );
        if !targets.folder.eq_ignore_ascii_case("INBOX")
            && self.resolve(&folders, Role::Junk).as_deref() != Some(&targets.folder)
        {
            let t = targets.clone();
            item(
                "mail-org-inbox",
                IconName::FolderInput,
                false,
                false,
                Box::new(move || self.submit(mail, t.clone(), Action::Move("INBOX".into()))),
            );
        }
        if self.resolve(&folders, Role::Trash).as_deref() == Some(&targets.folder) {
            let t = targets.clone();
            item(
                "mail-org-restore",
                IconName::ArchiveRestore,
                false,
                false,
                Box::new(move || self.submit(mail, t.clone(), Action::Restore)),
            );
            item(
                "mail-org-purge",
                IconName::Trash,
                false,
                true,
                Box::new(move || {
                    self.removal.set(Some(Removal {
                        target: targets.clone(),
                        whole: false,
                    }))
                }),
            );
        }
    }
    pub(in crate::pages::mailbox) fn tools(self, mail: Mailbox) -> AnyView {
        let menu = self.menu(mail, false);
        AnyView::new(view! {row(class="mail-org-list-tools"){
            {move||self.selection.with(|s|s.active.then(||{let count=s.chosen.len() as i64;view!{text(class="mail-list-count"){{gds::t_untracked!("mail-org-selected",count)}}}}))}
            IconButton(icon=IconName::ListTodo,label=text("mail-org-select"),size=ButtonSize::IconSm,toggled=Signal::derive_local(move||self.in_selection()),
                on:click=move |_|{if self.selection.with_untracked(|s|s.active){self.reset()}else{self.selection.update(|s|s.active=true);}}) {}
            {menu}
        }})
    }
    pub(in crate::pages::mailbox) fn app_entries(
        self,
        mail: Mailbox,
        model: &mut MenuModel,
        open: RwSignal<bool, LocalStorage>,
    ) {
        if !mail.account.with_value(|a| a.has_incoming()) {
            return;
        }
        model.item(
            text("mail-rules-title"),
            Some(IconName::ListTodo),
            None,
            false,
            false,
            UnsyncCallback::new(move |_| {
                open.set(false);
                self.open_rules(mail);
            }),
        );
        model.item(
            text("mail-sieve-title"),
            Some(IconName::ListTodo),
            None,
            false,
            false,
            UnsyncCallback::new(move |_| {
                open.set(false);
                self.open_sieve(mail);
            }),
        );
        model.item(
            text("mail-junk-title"),
            Some(IconName::CircleAlert),
            None,
            false,
            false,
            UnsyncCallback::new(move |_| {
                open.set(false);
                self.open_junk(mail)
            }),
        );
        model.item(
            text("mail-org-management"),
            Some(IconName::Folder),
            None,
            false,
            false,
            UnsyncCallback::new(move |_| {
                open.set(false);
                self.show(Dialog::Manage);
            }),
        );
    }
}
