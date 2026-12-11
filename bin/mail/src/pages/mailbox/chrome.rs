//! Suite window frame, folder navigation and active mailbox workspace.
mod content;
mod menu;
mod sidebar;
mod toolbar;
mod welcome;
use super::{Mailbox, Subpage};
use gds::{
    i18n::text_untracked as text,
    ui::{
        FrameFooterProps, FrameProps, FrameToolbarProps, FrameWorkspaceProps, IconButtonProps,
        IconName,
        about::{AboutDialogProps, Application},
        button::{ButtonProps, ButtonSize, ButtonVariant},
        frame::WindowDragAreaProps,
        notifications::NotificationHostProps,
        settings::SubpageToolbarTitleProps,
        sidebar::{SidebarState, use_sidebar_presentation},
    },
};
use zgui::prelude::*;
use zgui::view::Scoped;

impl Mailbox {
    fn account_label(self) -> String {
        self.account
            .with_value(|account| account.identity())
            .unwrap_or_else(|| text("mail-local-account"))
    }

    pub(super) fn folder_name(self, local: bool) -> String {
        let folder = self.folder.active.get();
        if folder != "INBOX" {
            return folder;
        }
        text(if local && self.folder.epoch.get().is_none() {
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
        self.reader.showing_reader.set(false);
        self.restore_list();
        self.reader.target.set(None);
    }

    pub(super) fn prepare_compose(self) {
        self.archive.close();
        self.conversations.close();
        self.close_subpage();
        self.search.leave();
        self.reader.target.set(None);
    }

    pub(super) fn compose_new(self) {
        self.prepare_compose();
        self.draft.new_message();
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
    let about = RwSignal::new_local(false);
    let folded = RwSignal::new_local(std::collections::HashSet::new());
    let sidebar = AnyView::new(view! {
        for page in move || [mail.subpage().filter(|p| *p != Subpage::Contacts)], key=|page:&Option<Subpage>| *page {
            {Scoped::new(move || match page {
                Some(Subpage::Settings) => mail.workspace.navigation(mail, presentation),
                Some(Subpage::Help) => mail.guide.navigation(presentation),
                Some(Subpage::Contacts) | None => mail.folders(presentation, local, folded),
            })}
        }
    });
    let tools = AnyView::new(view! {
        for page in move || [mail.subpage()], key=|page:&Option<Subpage>| *page {
            {Scoped::new(move || match page {
                Some(page) => AnyView::new(view! {
                    row(class="mail-toolbar") {
                        {toolbar::sidebar_toggle(collapsed, choice, rail_only)}
                        SubpageToolbarTitle(label=text(match page {
                            Subpage::Settings => "mail-settings-title", Subpage::Help => "mail-help-title", Subpage::Contacts => "mail-contacts",
                        }))
                        WindowDragArea(class="mail-toolbar-space") {}
                        {mail.app_menu(about, true)}
                    }
                }),
                None => mail.toolbar(local, collapsed, choice, rail_only, split, can_split),
            })}
        }
    });
    let application = AnyView::new(view! {
        for in_page in move || [mail.subpage().is_some()], key=|in_page:&bool| *in_page {
            {Scoped::new(move || if in_page {
                AnyView::new(view! { IconButton(icon=IconName::ArrowLeft, label=text("mail-subpage-back"), on:click=move |_|mail.back_from_subpage()) })
            } else { mail.app_menu(about, false) })}
        }
    });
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
    let account_label = format!(
        "{} · {}",
        text("mail-account-settings"),
        mail.account_label()
    );
    let accounts = AnyView::new(view! {
        Button(class="mail-footer-account", icon=IconName::User, variant=ButtonVariant::Ghost,
            size=ButtonSize::Sm, tooltip=account_label.clone(), a11y:label=account_label,
            on:click=move |_| mail.workspace.show_accounts(mail, false)) {
            {move || (!collapsed.get()).then(|| text("mail-account-settings"))}
        }
    });
    let hide_footer = move || matches!(mail.subpage(), Some(Subpage::Settings | Subpage::Help));
    let status = AnyView::new(view! {
        text(class = "mail-footer-status", a11y:role = zgui::vocab::Role::Status) {{move || {
            let status = mail.status.get();
            if mail.archive.active(mail) {
                mail.archive.footer()
            } else if !status.is_empty() {
                status
            } else if let Some(summary)=mail.folder.sync_summary.get(){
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
                    FrameToolbar(menu=application, controls=tools)
                    FrameWorkspace(sidebar = sidebar) {
                        {content::pages(mail, local, welcome, split, can_split)}
                    }
                    column(class="mail-footer-slot", class:mail-hidden=hide_footer, a11y:hidden=hide_footer) {
                        {mail.files.transfer_bar()}
                        FrameFooter(class="mail-account-footer", sidebar_status=accounts, status=status, controls=AnyView::new(activity))
                    }
                }
            }
            AboutDialog(open = about, application = Application::cargo("gds-mail")) {}
            {mail.search.library.dialog(mail)}
            {mail.privacy.dialog(mail)}
            {mail.diagnostics.dialog(move |export| mail.files.save(export), move |checks| mail.guide.troubleshoot(mail, checks), move || mail.privacy.show_settings())}
            {mail.files.confirmation()}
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
