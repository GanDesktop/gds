//! Suite window frame, three-slot sidebar navigation, single 48px top bar, and calm footer.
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
        keytips::KeytipHostProps,
        notifications::NotificationHostProps,
        settings::{SettingsFooterProps, SubpageToolbarTitleProps},
        sidebar::{SidebarState, use_sidebar_presentation},
        window::WidthTier,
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
    let rail_only =
        Signal::derive_local(move || WidthTier::from_width(width.get()) == WidthTier::Micro);
    let collapsed = Signal::derive_local(move || {
        rail_only.get()
            || choice
                .get()
                .unwrap_or(WidthTier::from_width(width.get()) != WidthTier::Wide)
    });
    let presentation = use_sidebar_presentation(Signal::derive_local(move || {
        SidebarState::from_collapsed(collapsed.get())
    }));
    let migration_factor = gds::appearance::motion::use_transition(
        Signal::derive_local(move || {
            if mail.subpage() == Some(Subpage::Migration) {
                0.0
            } else {
                1.0
            }
        }),
        160,
    );
    let side_width =
        Signal::derive_local(move || presentation.get().width() * migration_factor.get());
    let about = RwSignal::new_local(false);
    let folded = RwSignal::new_local(std::collections::HashSet::new());
    let welcome = !local && !mail.account.with_value(|a| a.has_incoming());

    let sidebar = AnyView::new(view! {
        for page in move || [mail.subpage()], key = |page: &Option<Subpage>| *page {
            {Scoped::new(move || match page {
                Some(Subpage::Settings) => mail.workspace.navigation(mail, presentation),
                Some(Subpage::Help) => mail.guide.navigation(presentation),
                Some(Subpage::Contacts) => mail.contacts.navigation(presentation),
                Some(Subpage::Migration) => AnyView::new(()),
                None => mail.folders(presentation, local, folded),
            })}
        }
    });

    let tools = AnyView::new(view! {
        for page in move || [mail.subpage()], key = |page: &Option<Subpage>| *page {
            {Scoped::new(move || match page {
                Some(Subpage::Settings) => AnyView::new(view! {
                    row(class = "mail-toolbar") {
                        {toolbar::sidebar_toggle(collapsed, choice, rail_only)}
                        SubpageToolbarTitle(label = mail.workspace.toolbar_title())
                    }
                }),
                Some(Subpage::Contacts) => AnyView::new(view! {
                    row(class = "mail-toolbar") {
                        {toolbar::sidebar_toggle(collapsed, choice, rail_only)}
                        SubpageToolbarTitle(label = mail.contacts.toolbar_title())
                    }
                }),
                Some(Subpage::Help) => AnyView::new(view! {
                    row(class = "mail-toolbar") {
                        {toolbar::sidebar_toggle(collapsed, choice, rail_only)}
                        SubpageToolbarTitle(label = text("mail-help-title"))
                    }
                }),
                Some(Subpage::Migration) => AnyView::new(view! {
                    row(class = "mail-toolbar") {
                        SubpageToolbarTitle(label = text("mail-migration-title"))
                    }
                }),
                None => mail.toolbar(local, welcome, collapsed, choice, rail_only),
            })}
        }
    });

    let application = AnyView::new(view! {
        for in_page in move || [mail.subpage().is_some()], key = |in_page: &bool| *in_page {
            {Scoped::new(move || if in_page {
                AnyView::new(view! {
                    IconButton(
                        icon = IconName::ArrowLeft,
                        label = text("mail-subpage-back"),
                        on:click = move |_| mail.back_from_subpage(),
                    )
                })
            } else {
                mail.app_menu(about)
            })}
        }
    });

    let shortcut_node = NodeRef::new();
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
        {move || match mail.subpage() {
            Some(Subpage::Settings) => AnyView::new(view! { SettingsFooter(label = text("mail-settings-saved-auto")) }),
            Some(Subpage::Contacts) => AnyView::new(view! { SettingsFooter(label = mail.contacts.toolbar_title()) }),
            Some(Subpage::Help) => AnyView::new(view! { SettingsFooter(label = text("mail-help-title")) }),
            Some(Subpage::Migration) => AnyView::new(view! { SettingsFooter(label = text("mail-migration-title")) }),
            None => AnyView::new(view! {
                text(class = "mail-footer-status", a11y:role = zgui::vocab::Role::Status) {{move || {
                    let status = mail.status.get();
                    if mail.draft.is_editor_reactive() {
                        mail.draft.footer_status()
                    } else if mail.archive.active(mail) {
                        mail.archive.footer()
                    } else if mail.search.is_open() {
                        String::new()
                    } else if !status.is_empty() {
                        status
                    } else if let Some(summary) = mail.folder.sync_summary.get() {
                        summary.label()
                    } else if mail.offline.get() && !local && !welcome {
                        text("mail-work-offline")
                    } else {
                        String::new()
                    }
                }}}
            }),
        }}
    });
    let activity = AnyView::new(move || {
        (mail.subpage().is_none() && !local && mail.account.with_value(|a| a.has_incoming()))
            .then(|| mail.sync.footer_popover(mail))
    });

    let sidebar_footer = AnyView::new(view! {
        for show_contacts in move || [mail.subpage().is_none()], key = |show: &bool| *show {
            {Scoped::new(move || if show_contacts {
                mail.contacts_footer_button(presentation)
            } else {
                AnyView::new(())
            })}
        }
    });

    AnyView::new(view! {
        KeytipHost {
            NotificationHost {
                Frame(sidebar_width = side_width) {
                    column(
                        class = "mail-window",
                        node_ref = shortcut_node,
                        on:ime_preedit:capture = move |event: &mut EventCx<'_, events::ImePreedit>| {
                            if let zgui::vocab::ImeEvent::Preedit { text, .. } = &**event {
                                mail.keys.composing.set(!text.is_empty());
                            }
                        },
                        on:ime_commit:capture = move |_| mail.keys.composing.set(false),
                        on:ime_end:capture = move |_| mail.keys.composing.set(false),
                        on:focus_out = move |_| mail.keys.composing.set(false),
                        on:key_down = move |ev| mail.keys.key(mail, shortcut_node, ev),
                    ) {
                        FrameToolbar(menu = application, controls = tools)
                        FrameWorkspace(sidebar = sidebar) {
                            {content::pages(mail, local, welcome, split, can_split)}
                        }
                        column(class = "mail-footer-slot") {
                            FrameFooter(
                                class = "mail-account-footer",
                                sidebar_status = sidebar_footer,
                                status = status,
                                controls = activity,
                            )
                        }
                    }
                }
                AboutDialog(open = about, application = Application::cargo("gds-mail")) {}
                {mail.search.library.dialog(mail)}
                {mail.privacy.dialog(mail)}
                {mail.files.confirmation()}
                {folder_dialogs}
                {mail.reminders.dialog(mail)}
                {mail.organize.dialogs(mail)}
            }
        }
    })
}
