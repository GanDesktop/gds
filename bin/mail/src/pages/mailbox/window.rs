//! Window entry points. Only an inbox launches account synchronization and queued delivery.
use super::*;
use zgui::view::Scoped;

pub(super) fn inbox(
    host: desktop::Host,
    offline: bool,
    account: transport::Account,
    services: WindowServices,
) -> AnyView {
    mount(Entry::Inbox(host), offline, account, services)
}

pub(super) fn documents(
    messages: Rc<Vec<Message>>,
    account: transport::Account,
    services: WindowServices,
) -> AnyView {
    mount(Entry::Documents(messages), true, account, services)
}

#[cfg(feature = "mail-e2e")]
pub(super) fn headless_inbox(
    offline: bool,
    account: transport::Account,
    services: WindowServices,
    on_mount: Rc<dyn Fn(Mailbox)>,
) -> AnyView {
    mount(Entry::Headless(on_mount), offline, account, services)
}

enum Entry {
    Inbox(desktop::Host),
    Documents(Rc<Vec<Message>>),
    #[cfg(feature = "mail-e2e")]
    Headless(Rc<dyn Fn(Mailbox)>),
}

fn mount(
    entry: Entry,
    offline: bool,
    account: transport::Account,
    services: WindowServices,
) -> AnyView {
    super::styles::install();
    services.ui.display.setup_timestamps();
    let entry = StoredValue::new_local(entry);
    let screen = try_use_window().map(|window| window.size());
    let width = Signal::derive_local(move || {
        screen.map_or(gds::ui::window::INITIAL_WIDTH, |size| size.get().width.0)
    });
    let workspace = workspace::Panel::new(width, services.ui.display);
    let split = workspace.split;
    let can_split = workspace.can_split;
    let single_pane = Signal::derive_local(move || !split.get());
    let profiles = profiles::Profiles::new(account);
    AnyView::new(view! {
        for version in move || [profiles.generation.get()], key = |version: &u64| *version {
            {Scoped::new(move || {
                let documents = entry.with_value(|entry| match entry {
                    Entry::Documents(messages) if version == 0 => Some(messages.clone()),
                    _ => None,
                });
                let local = documents.is_some();
                let mail = Mailbox::new(documents.unwrap_or_default(), single_pane, workspace, offline, profiles, services);
                if local {
                    mail.reader.showing_reader.set(mail.reader.messages.with_untracked(|items| items.len() == 1));
                } else {
                    entry.with_value(|entry| {
                        let host = match entry {
                            Entry::Inbox(host) => Some(host),
                            Entry::Documents(_) => None,
                            #[cfg(feature = "mail-e2e")]
                            Entry::Headless(_) => None,
                        };
                        start_inbox(mail, host);
                        #[cfg(feature = "mail-e2e")]
                        if let Entry::Headless(callback) = entry {
                            callback(mail);
                        }
                    });
                }
                AnyView::new(view! {
                    for language in move || [Gds::current().i18n().language()], key = |language: &gds::i18n::Language| *language {
                        {Scoped::new(move || {
                            if !local && let Some(window)=try_use_window() { window.set_title(text("mail-title")); }
                            let _ = language;
                            chrome::window(mail,local,width,split,can_split)
                        })}
                    }
                })
            })}
        }
    })
}

fn start_inbox(mail: Mailbox, host: Option<&desktop::Host>) {
    mail.restore_order("INBOX");
    mail.seen.observe(mail);
    mail.draft.restore();
    if mail.offline.get_untracked() {
        mail.draft.queue.restore_offline(mail);
    } else {
        mail.draft.queue.reconnect(mail);
    }
    mail.sync.start(mail, host.is_none());
    mail.draft.queue.start_clock(mail);
    mail.reminders.start(mail);
    mail.contacts.start_directories(mail);
    if mail.profiles.current().has_incoming() {
        mail.organize.initialize(mail);
        mail.search.library.reload(mail);
        mail.load_folders(!mail.offline.get_untracked());
        if let Some((folder, epoch, uid)) = mail.profiles.take_target() {
            mail.open_cached_hit(folder, epoch, uid);
        } else {
            mail.reload_list(false);
        }
    }
    if mail.profiles.has_notice() {
        mail.workspace.show_accounts(mail, false);
    }
    if let Some(host) = host {
        host.attach(mail);
    }
}
