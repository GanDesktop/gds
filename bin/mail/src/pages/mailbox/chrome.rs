//! Suite window frame, folder navigation and active mailbox workspace.
use super::Mailbox;
use gds::{
    app::Gds,
    appearance::theme::Mode,
    i18n::text_untracked as text,
    ui::{
        FrameFooterProps, FrameProps, FrameToolbarProps, FrameWorkspaceProps, IconButtonProps,
        IconName, IconProps, NavItemProps,
        about::{AboutDialogProps, Application},
        button::{ApplicationMenuButtonProps, ButtonProps},
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        navigation::NavItemLabelProps,
        notifications::NotificationHostProps,
        sidebar::{
            SideBarContentProps, SideBarFooterProps, SideBarHeaderProps, SideBarProps,
            SideBarSectionContentProps, SideBarSectionHeaderProps, SideBarSectionProps,
            SideBarSectionTitleProps, SidebarPresentation, SidebarState, use_sidebar_presentation,
        },
    },
};
use zgui::view::Scoped;
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
};
use zgui_ui_primitives::{Align, Placement, Side};

impl Mailbox {
    pub(super) fn folder_name(self, local: bool) -> String {
        let folder = self.active_folder.get();
        if folder != "INBOX" {
            return folder;
        }
        text(if local && self.epoch.get().is_none() {
            "mail-local-files"
        } else {
            "mail-folder"
        })
    }

    fn show_inbox(self) {
        self.archive.close();
        self.profiles.close();
        self.search.leave();
        self.draft.visible.set(false);
        self.showing_reader.set(false);
        self.restore_list();
        self.target.set(None);
    }

    fn app_menu(self, about: RwSignal<bool, LocalStorage>) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut model = MenuModel::new();
            model.item(
                text("mail-contacts"),
                Some(IconName::Users),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.contacts.show(self);
                }),
            );
            model.item(
                text("mail-migration-title"),
                Some(IconName::FolderInput),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.migration.show(self);
                }),
            );
            model.item(
                text("mail-open-eml"),
                Some(IconName::FolderOpen),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.open_eml();
                }),
            );
            model.item(
                text("mail-watched-entry"),
                Some(IconName::Star),
                None,
                !self.account.with_value(|a| a.has_incoming()),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.conversations.show_watched(self);
                }),
            );
            model.item(
                text("mail-sync-tasks"),
                Some(IconName::RefreshCw),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.sync.show();
                }),
            );
            self.organize.app_entries(self, &mut model, open);
            model.item(
                text("mail-subscriptions"),
                Some(IconName::FolderOpen),
                None,
                !self.account.with_value(|a| a.has_incoming()),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.folder_tools.show();
                }),
            );
            model.item(
                text("mail-storage-title"),
                None,
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.storage.show(self);
                }),
            );
            model.item(
                text("mail-download-title"),
                None,
                None,
                !self.account.with_value(|a| a.has_incoming()),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.downloads.show(self);
                }),
            );
            model.item(
                text("mail-evict-title"),
                None,
                None,
                self.epoch.get().is_none() || self.draft.visible.get(),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.folder_tools
                        .confirm_eviction(self.active_folder.get_untracked());
                }),
            );
            model.separator();
            let dark = Gds::current().appearance().theme().mode() == Mode::Dark;
            model.item(
                text(if dark { "mail-light" } else { "mail-dark" }),
                Some(IconName::Palette),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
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
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    about.set(true);
                }),
            );
            render_entries(model.entries)
        };
        AnyView::new(view! {
            box {
                ApplicationMenuButton(node_ref = anchor, application = Application::try_cargo("gds-mail"),
                    label = text("mail-app-menu"), active = Signal::derive_local(move || open.get()),
                    on:click = move |_| open.update(|v| *v = !*v)) {}
                AnchoredMenu(anchor = anchor, open = open, placement = Placement::new(Side::Bottom, Align::Start)) {{entries}}
            }
        })
    }

    fn compose_new(self) {
        self.archive.close();
        self.conversations.close();
        self.profiles.close();
        self.search.leave();
        self.target.set(None);
        self.draft.new_message();
    }

    fn folders(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
        local: bool,
    ) -> AnyView {
        let inbox_name = Signal::derive_local(move || {
            text(if local && self.epoch.get().is_none() {
                "mail-local-files"
            } else {
                "mail-folder"
            })
        });

        let identity = self
            .account
            .with_value(|a| a.identity())
            .unwrap_or_else(|| text("mail-local-account"));
        let nav = move |key: &'static str, icon: IconName, selected, action| {
            AnyView::new(view! {
                NavItem(selected = selected, tooltip = text(key), a11y:label = text(key),
                    icon = AnyView::new(view! { Icon(name = icon, size = 18.) }),
                    label = AnyView::new(view! { NavItemLabel {{text(key)}} }), on_click = action) {}
            })
        };
        let unified = (!local && self.account.with_value(|a| a.has_incoming())).then(|| {
            nav(
                "mail-unified",
                IconName::LayersArrowDown,
                Signal::derive_local(move || self.search.is_unified()),
                UnsyncCallback::new(move |_| self.search.unified(self)),
            )
        });
        let drafts = nav(
            "mail-drafts",
            IconName::FilePen,
            Signal::derive_local(move || {
                !self.profiles.open.get()
                    && !self.search.is_open()
                    && self.draft.visible.get()
                    && !self.draft.queue.open.get()
            }),
            UnsyncCallback::new(move |_| {
                self.conversations.close();
                self.profiles.close();
                self.search.leave();
                self.archive.close();
                self.draft.open_folder();
            }),
        );
        let outbox = nav(
            "mail-outbox",
            IconName::Send,
            Signal::derive_local(move || {
                !self.profiles.open.get()
                    && !self.search.is_open()
                    && self.draft.visible.get()
                    && self.draft.queue.open.get()
            }),
            UnsyncCallback::new(move |_| {
                self.conversations.close();
                self.profiles.close();
                self.search.leave();
                self.archive.close();
                self.draft.queue.show(self);
            }),
        );
        AnyView::new(view! {
            SideBar(presentation = presentation, label = text("mail-folders")) {
                SideBarHeader(class = "mail-compose-slot") {
                    Button(class = "mail-compose-action", icon = IconName::FilePen,
                        tooltip = text("mail-compose"), a11y:label = text("mail-compose"),
                        on:click = move |_| self.compose_new()) {
                        {move || presentation.get().actions_visible().then(|| text("mail-compose"))}
                    }
                }
                SideBarContent(class = "mail-folders") {
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{identity}} }
                        SideBarSectionContent {
                            {unified}
                            NavItem(selected = Signal::derive_local(move || !self.archive.active(self) && !self.conversations.is_open() && !self.profiles.open.get() && !self.search.is_open() && !self.draft.visible.get() && self.active_folder.with(|f| f == "INBOX")),
                                tooltip = inbox_name, a11y:label = move || inbox_name.get(),
                                icon = AnyView::new(view! { Icon(name = IconName::FolderDown, size = 18.) }),
                                label = AnyView::new(view! { NavItemLabel {{move || inbox_name.get()}} }),
                                on_click = UnsyncCallback::new(move |_| self.switch_folder("INBOX".into()))) {}
                        }
                    }
                    {move || {
                        let folders = self.folders.get().into_iter().filter(|folder| folder.name != "INBOX").collect::<Vec<_>>();
                        (!folders.is_empty()).then(|| view! {
                            SideBarSection {
                                SideBarSectionHeader { SideBarSectionTitle {{text("mail-folders")}} }
                                SideBarSectionContent {
                                    {folders.into_iter().map(|folder| {
                                        let name = folder.name;
                                        let selected_name = name.clone();
                                        let target = name.clone();
                                        let icon = folder.flags.iter().find_map(|flag| match flag.to_ascii_lowercase().as_str() {
                                            "\\sent" => Some(IconName::Send),
                                            "\\archive" => Some(IconName::Archive),
                                            "\\trash" => Some(IconName::Trash),
                                            _ => None,
                                        }).unwrap_or(IconName::Folder);
                                        AnyView::new(view! {
                                            NavItem(selected = Signal::derive_local(move || !self.archive.active(self) && !self.conversations.is_open() && !self.profiles.open.get() && !self.search.is_open() && !self.draft.visible.get() && self.active_folder.with(|f| f == &selected_name)),
                                                disabled = !folder.selectable, tooltip = name.clone(),
                                                icon = AnyView::new(view! { Icon(name = icon, size = 18.) }),
                                                label = AnyView::new(view! { NavItemLabel {{name}} }),
                                                on_click = UnsyncCallback::new(move |_| self.switch_folder(target.clone()))) {}
                                        })
                                    }).collect::<Vec<_>>()}
                                }
                            }
                        }.into_view())
                    }}
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-on-device")}} }
                        SideBarSectionContent {
                            {drafts}
                            {outbox}
                            {nav("mail-local-title",IconName::Archive,Signal::derive_local(move || self.archive.active(self)),UnsyncCallback::new(move |_|self.archive.show(self)))}
                        }
                    }
                    {self.search.library.sidebar(self)}
                }
                SideBarFooter(class = "mail-sidebar-footer") {
                    {nav("mail-contacts", IconName::Users, Signal::stored_local(false),
                        UnsyncCallback::new(move |_| self.contacts.show(self)))}
                    NavItem(selected = Signal::derive_local(move || self.profiles.open.get()),
                        tooltip = text("mail-account-settings"), a11y:label = text("mail-account-settings"),
                        icon = AnyView::new(view! { Icon(name = IconName::Settings, size = 18.) }),
                        label = AnyView::new(view! { NavItemLabel {{text("mail-account-settings")}} }),
                        on_click = UnsyncCallback::new(move |_| { self.conversations.close(); self.search.leave(); self.archive.close(); self.profiles.show(false); })) {}
                }
            }
        })
    }

    fn toolbar(
        self,
        local: bool,
        collapsed: Signal<bool, LocalStorage>,
        choice: RwSignal<Option<bool>>,
        rail_only: Signal<bool, LocalStorage>,
        split: RwSignal<bool>,
        can_split: Signal<bool, LocalStorage>,
    ) -> AnyView {
        let incoming = self.account.with_value(|a| a.has_incoming());
        let search = (local || incoming).then(|| self.search.bar(self, local));
        let receive = (incoming && !local).then(|| AnyView::new(view! {
            IconButton(icon = IconName::RefreshCw, label = text("mail-receive"),
                loading = Signal::derive_local(move || self.fetching.get()), on:click = move |_| self.receive())
        }));
        AnyView::new(view! {
            row(class = "mail-toolbar") {
                box(class:mail-hidden = move || rail_only.get()) {
                    IconButton(icon = IconName::PanelLeft, label = text("mail-sidebar-toggle"),
                        toggled = Signal::derive_local(move || !collapsed.get()),
                        on:click = move |_| choice.set(Some(!collapsed.get_untracked())))
                }
                for _back in move || self.single_pane.get().then_some(()), key = |_: &()| () {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-back-list"),
                        disabled = Signal::derive_local(move || !self.showing_reader.get() || self.draft.visible.get() || self.profiles.open.get() || self.archive.active(self) || self.search.is_open() || self.conversations.is_open()),
                        on:click = move |_| self.show_inbox())
                }
                {move || (self.profiles.previous_search.with(Option::is_some) && !self.search.is_open() && self.showing_reader.get() && !self.profiles.open.get() && !self.draft.visible.get()).then(|| AnyView::new(view! {
                    IconButton(icon=IconName::List,label=text("mail-results-back"),on:click=move |_| {
                        if let Some(state)=self.profiles.previous_search.get_untracked() { self.search.restore(self,state); }
                    })
                }))}
                {search}
                box(class = "mail-toolbar-space") {}
                {receive}
                {move || (can_split.get() && (local || incoming) && !self.profiles.open.get()
                    && !self.archive.active(self) && !self.search.is_open() && !self.draft.visible.get() && !self.conversations.is_open()).then(|| view! {
                    IconButton(icon = IconName::PanelRight, label = text("mail-split-reader"),
                        toggled = Signal::derive_local(move || split.get()),
                        on:click = move |_| {
                            split.update(|value| *value = !*value);
                            if !split.get_untracked() { self.showing_reader.set(false); self.restore_list(); }
                        })
                }.into_view())}
            }
        })
    }
}

pub(super) fn window(
    mail: Mailbox,
    local: bool,
    width: Signal<f32, LocalStorage>,
    split: RwSignal<bool>,
    can_split: Signal<bool, LocalStorage>,
) -> AnyView {
    let choice = RwSignal::new(None::<bool>);
    let rail_only = Signal::derive_local(move || width.get() < gds::ui::window::MICRO_WIDTH);
    let collapsed = Signal::derive_local(move || {
        rail_only.get() || choice.get().unwrap_or(width.get() < 1000.)
    });
    let presentation = use_sidebar_presentation(Signal::derive_local(move || {
        SidebarState::from_collapsed(collapsed.get())
    }));
    let side_width = Signal::derive_local(move || presentation.get().width());
    let reading_alone = Memo::new(move |_| {
        mail.single_pane.get() && mail.showing_reader.get() && mail.has_matches()
    });
    let about = RwSignal::new_local(false);
    let active = Memo::new(move |_| mail.key());
    let sidebar = mail.folders(presentation, local);
    let tools = mail.toolbar(local, collapsed, choice, rail_only, split, can_split);
    let application = mail.app_menu(about);
    let welcome = !local && !mail.account.with_value(|a| a.has_incoming());
    let shortcut_node = NodeRef::new();
    // A newly opened window or a removed list row can leave the window without a focused node.
    let shortcuts = zgui::reactive::RenderEffect::new(move |previous: Option<Option<_>>| {
        shortcut_node.get()?;
        previous
            .flatten()
            .or_else(|| shortcut_node.window_shortcut())
    });
    zgui::reactive::on_cleanup_local(move || drop(shortcuts));
    let folder_dialogs = mail.folder_tools.view(mail);
    let status = AnyView::new(view! {
        text(class = "mail-footer-status", a11y:role = zgui::vocab::Role::Status) {{move || {
            let status = mail.status.get();
            if mail.archive.active(mail) {
                mail.archive.footer()
            } else if status.is_empty() && !welcome && !mail.draft.visible.get() && !mail.profiles.open.get()
                && !mail.search.is_open() && !mail.conversations.is_open() {
                gds::t!("mail-page-total", count = mail.messages.with(|m| m.len() as i64))
            } else {
                status
            }
        }}}
    });
    AnyView::new(view! {
        NotificationHost {
            Frame(sidebar_width = side_width) {
                column(class = "mail-window", node_ref=shortcut_node, on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if ev.modifiers.control() && ev.key.as_str().is_some_and(|k| k.eq_ignore_ascii_case("k")) {
                        ev.prevent_default(); mail.search.focus();
                    } else if (ev.modifiers.control() || ev.modifiers.meta()) && ev.key.as_str().is_some_and(|k|k.eq_ignore_ascii_case("f"))
                        && !mail.draft.visible.get_untracked() && !mail.search.is_open_untracked() && !mail.profiles.open.get_untracked()
                        && !mail.conversations.is_open_untracked() && (mail.archive.open.get_untracked() || !mail.single_pane.get_untracked() || mail.showing_reader.get_untracked())
                    {
                        ev.prevent_default(); mail.find_shortcut.update(|n|*n=n.wrapping_add(1));
                    }
                }) {
                    FrameToolbar(left = AnyView::new(view! {
                        row(class = "mail-app-heading") {
                            {application}
                            {move || presentation.get().actions_visible().then(|| view! {
                                text(class = "mail-app-name") {{text("mail-title")}}
                            })}
                        }
                    }), controls = tools)
                    FrameWorkspace(sidebar = sidebar) {
                        for _settings in move || mail.profiles.open.get().then_some(()), key = |_: &()| () {
                            {Scoped::new(move || super::accounts::view(mail))}
                        }
                        {mail.archive.view(mail)}
                        {mail.search.view(mail)}
                        {mail.conversations.view(mail)}
                        column(class = "mail-center", class:mail-hidden = move || mail.archive.active(mail) || mail.search.is_open() || mail.profiles.open.get() || mail.conversations.is_open()) {
                            {move || mail.target.get().filter(|_| !mail.draft.visible.get()).map(|url| AnyView::new(super::reader::link_bar(mail, mail.target, url)))}
                            {move || (welcome && !mail.draft.visible.get()).then(|| view! {
                                column(class = "mail-welcome") {
                                    {Application::cargo("gds-mail").artwork_svg().map(|svg| view! {
                                        vector(class = "mail-welcome-icon", a11y:hidden = true, prop:svg = zgui::vocab::PropValue::from(svg))
                                    })}
                                    text(class = "mail-welcome-title") {{text("mail-welcome-title")}}
                                    text(class = "mail-welcome-hint") {{text("mail-welcome-hint")}}
                                    row(class = "mail-welcome-actions") {
                                        Button(icon = IconName::User, on:click = move |_| mail.profiles.show(true)) {{text("mail-welcome-account")}}
                                        Button(icon = IconName::FolderOpen, variant = gds::ui::button::ButtonVariant::Outline,
                                            on:click = move |_| mail.open_eml()) {{text("mail-open-eml")}}
                                        Button(icon = IconName::FolderInput, variant = gds::ui::button::ButtonVariant::Outline,
                                            on:click = move |_| mail.migration.show(mail)) {{text("mail-migration-title")}}
                                    }
                                }
                            })}
                            row(class = "mail-panes", class:mail-hidden = move || welcome && !mail.draft.visible.get()) {
                                column(class = "mail-list-slot", class:mail-list-full = move || mail.single_pane.get() || !mail.has_matches(), class:mail-list-table = move || mail.single_pane.get() && can_split.get(),
                                    class:mail-hidden = move || mail.draft.visible.get() || reading_alone.get()) {
                                    {mail.folder_header(local)}
                                    {mail.list(local)}
                                }
                                column(class = "mail-reading-slot", class:mail-hidden = move || mail.draft.visible.get() || !mail.has_matches() || (mail.single_pane.get() && !mail.showing_reader.get())) {
                                    for key in move || mail.has_matches().then(|| active.get()), key = |key: &super::PageKey| *key {
                                        {mail.page(key, active)}
                                    }
                                }
                                {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                            }
                        }
                    }
                    FrameFooter(status = status)
                }
            }
            AboutDialog(open = about, application = Application::cargo("gds-mail")) {}
            {mail.search.library.dialog(mail)}
            {mail.privacy.dialog(mail)}
            {mail.files.confirmation()}
            {mail.contacts.view(mail)}
            {mail.migration.dialog(mail)}
            {folder_dialogs}
            {mail.downloads.dialog(mail)}
            {mail.storage.dialog(mail)}
            {mail.sync.dialog(mail)}
            {mail.organize.dialogs(mail)}
        }
    })
}
