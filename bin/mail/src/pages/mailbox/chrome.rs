//! Suite window frame, folder navigation and active mailbox workspace.
mod sidebar;
use super::Mailbox;
use gds::{
    app::Gds,
    appearance::theme::Mode,
    i18n::text_untracked as text,
    ui::{
        FrameFooterProps, FrameProps, FrameToolbarProps, FrameWorkspaceProps, IconButtonProps,
        IconName,
        about::{AboutDialogProps, Application},
        button::{ApplicationMenuButtonProps, ButtonProps, ButtonSize, ButtonVariant},
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        notifications::NotificationHostProps,
        sidebar::{SidebarState, use_sidebar_presentation},
    },
};
use zgui::view::Scoped;
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
};
use zgui_ui::{ResizableHandleProps, ResizablePanelGroupProps, ResizablePanelProps};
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
            model.separator();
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
    let standalone_list =
        Signal::derive_local(move || mail.single_pane.get() || !mail.has_matches());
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
            } else if status.is_empty() && mail.offline.get() && !local && !welcome {
                text("mail-work-offline")
            } else {
                status
            }
        }}}
    });
    let activity = (!local && mail.account.with_value(|a| a.has_incoming())).then(|| AnyView::new(view! {
        Button(class = "mail-footer-activity", icon = IconName::Clock, variant = ButtonVariant::Ghost,
            size = ButtonSize::Sm, tooltip = text("mail-sync-tasks"), a11y:label = text("mail-sync-tasks"),
            on:click = move |_| mail.sync.show()) {
            {move || (!rail_only.get()).then(|| text("mail-sync-tasks"))}
        }
    }));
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
                            ResizablePanelGroup(class = "mail-panes",
                                attr:data-single = move || standalone_list.get().then(|| String::from("true")),
                                class:mail-hidden = move || welcome || mail.draft.visible.get()) {
                                ResizablePanel(default_size = 36., min_size = 32., max_size = 56., class = "mail-list-slot",
                                    class:mail-list-table = move || mail.single_pane.get() && can_split.get(),
                                    class:mail-hidden = move || reading_alone.get()) {
                                    {mail.folder_header(local)}
                                    {mail.list(local)}
                                }
                                ResizableHandle(label = text("mail-resize-panes"), class = "mail-pane-divider",
                                    class:mail-hidden = move || standalone_list.get())
                                ResizablePanel(default_size = 64., class = "mail-reading-slot",
                                    class:mail-hidden = move || !mail.has_matches() || (mail.single_pane.get() && !mail.showing_reader.get())) {
                                    for key in move || mail.has_matches().then(|| active.get()), key = |key: &super::PageKey| *key {
                                        {mail.page(key, active)}
                                    }
                                }
                            }
                            {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                        }
                    }
                    {mail.files.transfer_bar()}
                    FrameFooter(status = status, controls = AnyView::new(activity))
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
