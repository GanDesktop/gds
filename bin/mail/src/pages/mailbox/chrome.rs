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
        button::{ApplicationMenuButtonProps, ButtonProps, ButtonSize},
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        navigation::NavItemLabelProps,
        notifications::NotificationHostProps,
        sidebar::{
            SideBarContentProps, SideBarProps, SideBarSectionContentProps,
            SideBarSectionHeaderProps, SideBarSectionProps, SideBarSectionTitleProps,
            SidebarPresentation, SidebarState, use_sidebar_presentation,
        },
    },
};
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
};
use zgui_ui_primitives::{Align, Placement, Side};

impl Mailbox {
    pub(super) fn folder_name(self, local: bool) -> String {
        text(if local && self.epoch.get().is_none() {
            "mail-local-files"
        } else {
            "mail-folder"
        })
    }

    fn show_inbox(self) {
        self.draft.visible.set(false);
        self.showing_reader.set(false);
        self.target.set(None);
    }

    fn app_menu(self, about: RwSignal<bool, LocalStorage>) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut model = MenuModel::new();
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

    fn folders(
        self,
        presentation: Signal<SidebarPresentation, LocalStorage>,
        local: bool,
    ) -> AnyView {
        let inbox_name = Signal::derive_local(move || self.folder_name(local));

        AnyView::new(view! {
            SideBar(presentation = presentation, label = text("mail-folders")) {
                SideBarContent(class = "mail-folders") {
                    SideBarSection {
                        SideBarSectionHeader { SideBarSectionTitle {{text("mail-folders")}} }
                        SideBarSectionContent {
                            NavItem(selected = Signal::derive_local(move || !self.draft.visible.get()),
                                tooltip = inbox_name, a11y:label = move || inbox_name.get(),
                                icon = AnyView::new(view! { Icon(name = IconName::FolderOpen, size = 18.) }),
                                label = AnyView::new(view! { NavItemLabel {{move || inbox_name.get()}} }),
                                on_click = UnsyncCallback::new(move |_| self.show_inbox())) {}
                            NavItem(selected = Signal::derive_local(move || self.draft.visible.get()),
                                disabled = Signal::derive_local(move || !self.draft.has_content() && !self.draft.visible.get()),
                                tooltip = text("mail-drafts"), a11y:label = text("mail-drafts"),
                                icon = AnyView::new(view! { Icon(name = IconName::FilePen, size = 18.) }),
                                label = AnyView::new(view! { NavItemLabel {{text("mail-drafts")}} }),
                                on_click = UnsyncCallback::new(move |_| self.draft.visible.set(true))) {}
                        }
                    }
                }
            }
        })
    }

    fn toolbar(
        self,
        local: bool,
        collapsed: Signal<bool, LocalStorage>,
        choice: RwSignal<Option<bool>>,
    ) -> AnyView {
        let identity = [
            "GDS_MAIL_IMAP_USER",
            "GDS_MAIL_USER",
            "GDS_MAIL_SMTP_USER",
            "GDS_MAIL_FROM",
        ]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| text("mail-local-account"));
        let previous = self.neighbor(false);
        let next = self.neighbor(true);
        AnyView::new(view! {
            row(class = "mail-toolbar") {
                box(class:mail-hidden = move || self.single_pane.get()) {
                    IconButton(icon = IconName::PanelLeft, label = text("mail-sidebar-toggle"),
                        toggled = Signal::derive_local(move || !collapsed.get()),
                        on:click = move |_| choice.set(Some(!collapsed.get_untracked())))
                }
                box(class:mail-hidden = move || !self.single_pane.get()) {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-back-list"),
                        disabled = Signal::derive_local(move || !self.showing_reader.get() || self.draft.visible.get()),
                        on:click = move |_| self.show_inbox())
                }
                row(class = "mail-step", class:mail-hidden = move || self.single_pane.get() || self.draft.visible.get()) {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-previous"),
                        disabled = Signal::derive_local(move || previous.get().is_none()),
                        on:click = move |_| { if let Some(i) = previous.get_untracked() { self.open_message(i); } })
                    IconButton(icon = IconName::ArrowRight, label = text("mail-next"),
                        disabled = Signal::derive_local(move || next.get().is_none()),
                        on:click = move |_| { if let Some(i) = next.get_untracked() { self.open_message(i); } })
                }
                row(class = "mail-location") {
                    Icon(name = IconName::User, size = 14.)
                    text(class = "mail-location-account") {{identity}}
                    Icon(name = IconName::ChevronRight, size = 12.)
                    text(class = "mail-location-folder") {{move || if self.draft.visible.get() { text("mail-drafts") } else { self.folder_name(local) }}}
                }
                IconButton(icon = IconName::RefreshCw, label = text("mail-receive"),
                    loading = Signal::derive_local(move || self.fetching.get()), on:click = move |_| self.receive())
                box(class:mail-hidden = move || self.draft.visible.get()) {
                Button(icon = IconName::Pencil, size = ButtonSize::Sm, class = "mail-new", a11y:label = text("mail-compose"),
                    on:click = move |_| { self.target.set(None); self.draft.visible.set(true); }) {
                    {text("mail-compose")}
                }
                }
            }
        })
    }
}

pub(super) fn window(mail: Mailbox, local: bool, width: Signal<f32, LocalStorage>) -> AnyView {
    let choice = RwSignal::new(None::<bool>);
    let collapsed = Signal::derive_local(move || {
        mail.single_pane.get() || choice.get().unwrap_or(width.get() < 1000.)
    });
    let presentation = use_sidebar_presentation(Signal::derive_local(move || {
        SidebarState::from_collapsed(collapsed.get())
    }));
    let side_width = Signal::derive_local(move || presentation.get().width());
    let about = RwSignal::new_local(false);
    let active = Memo::new(move |_| mail.key());
    let sidebar = mail.folders(presentation, local);
    let tools = mail.toolbar(local, collapsed, choice);
    let application = mail.app_menu(about);
    let status = AnyView::new(view! {
        text(class = "mail-footer-status", a11y:role = zgui::vocab::Role::Status) {{move || {
            let status = mail.status.get();
            if status.is_empty() { gds::t!("mail-page-total", count = mail.messages.with(|m| m.len() as i64)) } else { status }
        }}}
    });
    AnyView::new(view! {
        NotificationHost {
            Frame(sidebar_width = side_width) {
                column(class = "mail-window") {
                    FrameToolbar(menu = application, controls = tools)
                    FrameWorkspace(sidebar = sidebar) {
                        column(class = "mail-center") {
                            {move || mail.target.get().filter(|_| !mail.draft.visible.get()).map(|url| AnyView::new(super::reader::link_bar(mail, mail.target, url)))}
                            row(class = "mail-panes") {
                                for _list in move || (!mail.draft.visible.get() && (!mail.single_pane.get() || !mail.showing_reader.get())).then_some(()), key = |_: &()| () {
                                    column(class = "mail-list-slot", class:mail-list-full = move || mail.single_pane.get()) {
                                        {mail.list(local)}
                                    }
                                }
                                for _reader in move || (!mail.single_pane.get() || mail.showing_reader.get()).then_some(()), key = |_: &()| () {
                                    column(class = "mail-reading-slot", class:mail-hidden = move || mail.draft.visible.get()) {
                                        for key in move || mail.has_matches().then(|| active.get()), key = |key: &super::PageKey| *key {
                                            {mail.page(key, active)}
                                        }
                                    }
                                }
                                {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                            }
                        }
                    }
                    FrameFooter(status = status)
                }
            }
            AboutDialog(open = about, application = Application::cargo("gds-mail"))
        }
    })
}
