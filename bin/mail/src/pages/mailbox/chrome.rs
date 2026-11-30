//! Suite window frame, folder navigation and active mailbox workspace.
mod sidebar;
mod welcome;
use super::{Mailbox, Subpage};
use gds::{
    app::Gds,
    appearance::theme::Mode,
    i18n::text_untracked as text,
    ui::{
        FrameFooterProps, FrameProps, FrameToolbarProps, FrameWorkspaceProps, IconButtonProps,
        IconName,
        about::{AboutDialogProps, Application},
        button::{ApplicationMenuButtonProps, ButtonProps, ButtonSize, ButtonVariant},
        frame::WindowDragAreaProps,
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        notifications::NotificationHostProps,
        settings::SubpageToolbarTitleProps,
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

    pub(super) fn show_inbox(self) {
        self.archive.close();
        self.close_subpage();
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
            if self.subpage().is_none() {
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
                model.separator();
            }
            model.item(
                text("mail-settings-title"),
                Some(IconName::Settings),
                gds::ui::Shortcut::parse("Ctrl+,"),
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.workspace.show(self);
                }),
            );
            model.item(
                text("mail-help-title"),
                Some(IconName::BookOpen),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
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
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        super::extensions::show(self, None);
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
                    text("mail-diag-title"),
                    None,
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.diagnostics.show(self);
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
            }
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
            if let Some(host) = zgui::reactive::use_local_context::<super::desktop::Host>() {
                model.item(
                    text("mail-work-quit"),
                    None,
                    gds::ui::Shortcut::parse("Ctrl+Q"),
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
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
                ApplicationMenuButton(node_ref = anchor, application = Application::try_cargo("gds-mail"),
                    label = text("mail-app-menu"), active = Signal::derive_local(move || open.get()),
                    on:click = move |_| open.update(|v| *v = !*v)) {}
                AnchoredMenu(anchor = anchor, open = open, placement = Placement::new(Side::Bottom, Align::Start)) {{entries}}
            }
        })
    }

    pub(super) fn prepare_compose(self) {
        self.archive.close();
        self.conversations.close();
        self.close_subpage();
        self.search.leave();
        self.target.set(None);
    }

    pub(super) fn compose_new(self) {
        self.prepare_compose();
        self.draft.new_message();
    }

    fn toolbar(
        self,
        local: bool,
        collapsed: Signal<bool, LocalStorage>,
        choice: RwSignal<Option<bool>>,
        rail_only: Signal<bool, LocalStorage>,
        split: Signal<bool, LocalStorage>,
        can_split: Signal<bool, LocalStorage>,
    ) -> AnyView {
        let incoming = self.account.with_value(|a| a.has_incoming());
        let search = (local || incoming).then(|| self.search.bar(self, local));
        let receive = move || {
            (incoming && !local && (self.is_mail_folder() || self.search.is_open())).then(|| AnyView::new(view! {
            IconButton(icon = IconName::RefreshCw, label = text("mail-receive"),
                loading = Signal::derive_local(move || self.fetching.get()), on:click = move |_| self.receive())
        }))
        };
        AnyView::new(view! {
            row(class = "mail-toolbar",class:mail-toolbar-has-search=local || incoming) {
                box(class:mail-hidden = move || rail_only.get()) {
                    IconButton(icon = IconName::PanelLeft, label = text("mail-sidebar-toggle"),
                        toggled = Signal::derive_local(move || !collapsed.get()),
                        on:click = move |_| choice.set(Some(!collapsed.get_untracked())))
                }
                for _back in move || (self.single_pane.get() && self.showing_reader.get() && self.is_mail_folder()).then_some(()), key = |_: &()| () {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-back-list"),
                        on:click = move |_| self.show_inbox())
                }
                {move || (self.profiles.previous_search.with(Option::is_some) && !self.search.is_open() && self.showing_reader.get() && !self.draft.visible.get()).then(|| AnyView::new(view! {
                    IconButton(icon=IconName::List,label=text("mail-results-back"),on:click=move |_| {
                        if let Some(state)=self.profiles.previous_search.get_untracked() { self.search.restore(self,state); }
                    })
                }))}
                {search}
                WindowDragArea(class = "mail-toolbar-space") {}
                {move || (!self.draft.visible.get() || self.archive.active(self)
                    || self.search.is_open() || self.conversations.is_open() || self.draft.in_folder()).then(|| view! {
                    Button(class="mail-toolbar-compose", icon=IconName::Pencil, size=ButtonSize::Sm,
                        tooltip=text("mail-compose"), a11y:label=text("mail-compose"),
                        on:click=move |_| self.compose_new()) {
                        {move || can_split.get().then(||text("mail-compose"))}
                    }
                }.into_view())}
                {receive}
                {move || (can_split.get() && (local || incoming)
                    && !self.archive.active(self) && !self.search.is_open() && !self.draft.visible.get() && !self.conversations.is_open()).then(|| view! {
                    IconButton(icon = IconName::PanelRight, label = text("mail-split-reader"),
                        toggled = Signal::derive_local(move || split.get()),
                        on:click = move |_| {
                            self.workspace.change(self, crate::features::workspace::Change::Split(Some(!split.get_untracked())));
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
    split: Signal<bool, LocalStorage>,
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
    let sidebar = AnyView::new(view! {
        for page in move || [mail.subpage()], key=|page:&Option<Subpage>| *page {
            {Scoped::new(move || match page {
                Some(Subpage::Settings) => mail.workspace.navigation(mail, presentation),
                Some(Subpage::Help) => mail.guide.navigation(presentation),
                None => mail.folders(presentation, local),
            })}
        }
    });
    let tools = AnyView::new(view! {
        for page in move || [mail.subpage()], key=|page:&Option<Subpage>| *page {
            {Scoped::new(move || match page {
                Some(page) => AnyView::new(view! {
                    row(class="mail-toolbar") {
                        box(class:mail-hidden=move || rail_only.get()) {
                            IconButton(icon=IconName::PanelLeft, label=text("mail-sidebar-toggle"),
                                toggled=Signal::derive_local(move || !collapsed.get()),
                                on:click=move |_| choice.set(Some(!collapsed.get_untracked())))
                        }
                        IconButton(icon=IconName::ArrowLeft, label=text("mail-subpage-back"),
                            on:click=move |_| mail.back_from_subpage())
                        SubpageToolbarTitle(label=text(match page {
                            Subpage::Settings => "mail-settings-title", Subpage::Help => "mail-help-title",
                        }))
                    }
                }),
                None => mail.toolbar(local, collapsed, choice, rail_only, split, can_split),
            })}
        }
    });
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
    mail.keys.install_reader(mail);
    let folder_dialogs = mail.folder_tools.view(mail);
    let status = AnyView::new(view! {
        text(class = "mail-footer-status", a11y:role = zgui::vocab::Role::Status) {{move || {
            let status = mail.status.get();
            if mail.archive.active(mail) {
                mail.archive.footer()
            } else if !status.is_empty() {
                status
            } else if let Some(summary)=mail.sync_summary.get(){
                summary.label()
            } else if mail.offline.get() && !local && !welcome {
                text("mail-work-offline")
            } else {
                String::new()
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
                column(class = "mail-window", node_ref=shortcut_node, on:ime_preedit:capture=move |event:&mut EventCx<'_,events::ImePreedit>|{
                    if let zgui::vocab::ImeEvent::Preedit{text,..}=&**event { mail.keys.composing.set(!text.is_empty()); }
                }, on:ime_commit:capture=move |_|mail.keys.composing.set(false),
                on:ime_end:capture=move |_|mail.keys.composing.set(false),
                on:focus_out=move |_|mail.keys.composing.set(false),
                on:key_down=move |ev|mail.keys.key(mail,shortcut_node,ev)) {
                    FrameToolbar(left = AnyView::new(view! {
                        row(class = "mail-app-heading") {
                            {application}
                            WindowDragArea {}
                        }
                    }), controls = tools)
                    FrameWorkspace(sidebar = sidebar) {
                        for _settings in move || mail.location.get().has_settings().then_some(()), key=|_:&()| () {
                            column(class="mail-page-stack",class:mail-hidden=move || mail.subpage() == Some(Subpage::Help), a11y:hidden=move || mail.subpage() == Some(Subpage::Help)) {
                                {Scoped::new(move || mail.workspace.content(mail))}
                            }
                        }
                        for _help in move || (mail.subpage() == Some(Subpage::Help)).then_some(()), key=|_:&()| () {
                            {Scoped::new(move || mail.guide.content(mail))}
                        }
                        column(class="mail-page-stack",class:mail-hidden=move || mail.subpage().is_some(), a11y:hidden=move || mail.subpage().is_some()) {
                            {mail.archive.view(mail)}
                            {mail.search.view(mail)}
                            {mail.conversations.view(mail)}
                            column(class = "mail-center", class:mail-hidden = move || mail.archive.active(mail) || mail.search.is_open() || mail.conversations.is_open()) {
                                {move || mail.target.get().filter(|_| !mail.draft.visible.get()).map(|url| AnyView::new(super::reader::link_bar(mail, mail.target, url)))}
                                {move || (welcome && !mail.draft.visible.get()).then(|| welcome::page(mail))}
                                ResizablePanelGroup(on_change=UnsyncCallback::new(move |sizes:Vec<f64>|{
                                        if let Some(first)=sizes.first() && can_split.get_untracked() && split.get_untracked(){
                                            mail.workspace.panel_size(mail,*first);
                                        }
                                    }),class = "mail-panes",
                                    attr:data-single = move || standalone_list.get().then(|| String::from("true")),
                                    class:mail-hidden = move || welcome || mail.draft.visible.get()) {
                                    ResizablePanel(default_size = f64::from(mail.workspace.layout.get_untracked().pane), min_size = 32., max_size = 56., class = "mail-list-slot",
                                        class:mail-hidden = move || reading_alone.get()) {
                                        for table in move || (!reading_alone.get()).then(|| mail.single_pane.get() && can_split.get()), key = |table: &bool| *table {
                                            column(class = if table {"mail-list-surface mail-list-table"} else {"mail-list-surface"}) {
                                                {mail.folder_header(local)}
                                                {mail.list(local,table)}
                                            }
                                        }
                                    }
                                    ResizableHandle(label = text("mail-resize-panes"), class = "mail-pane-divider",
                                        class:mail-hidden = move || standalone_list.get())
                                    ResizablePanel(default_size = f64::from(100-mail.workspace.layout.get_untracked().pane), class = "mail-reading-slot",
                                        class:mail-hidden = move || !mail.has_matches() || (mail.single_pane.get() && !mail.showing_reader.get())) {
                                        column(class="mail-reader-content",node_ref=mail.keys.reader,tabindex=Focus::Programmatic,
                                            a11y:role=Role::Region,a11y:label=text("mail-keys-reader"),a11y:description=text("mail-read-hint")) {
                                            for key in move || mail.has_matches().then(|| active.get()), key = |key: &super::PageKey| *key {
                                                {mail.page(key, active)}
                                            }
                                        }
                                    }
                                }
                                {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                            }
                        }
                    }
                    column(class="mail-footer-slot",class:mail-hidden=move || mail.subpage().is_some(), a11y:hidden=move || mail.subpage().is_some()) {
                        {mail.files.transfer_bar()}
                        FrameFooter(status = status, controls = AnyView::new(activity))
                    }
                }
            }
            AboutDialog(open = about, application = Application::cargo("gds-mail")) {}
            {mail.search.library.dialog(mail)}
            {mail.privacy.dialog(mail)}
            {mail.diagnostics.dialog(mail)}
            {mail.files.confirmation()}
            {mail.contacts.view(mail)}
            {mail.migration.dialog(mail)}
            {folder_dialogs}
            {mail.reminders.dialog(mail)}
            {mail.downloads.dialog(mail)}
            {mail.storage.dialog(mail)}
            {mail.sync.dialog(mail)}
            {mail.organize.dialogs(mail)}
        }
    })
}
