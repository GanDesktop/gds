mod accounts;
mod actions;
mod archive;
mod backup;
mod cloud;
mod contacts;
mod desktop;
mod diagnostics;
mod download;
mod identities;
mod junk;
mod meetings;
mod migrate;
mod protection;
mod rules;
mod search;
mod server_drafts;
mod sieve;
mod smime;
mod storage;
mod sync;
#[cfg(test)]
mod tests;

mod outbox;
mod pop3;
mod reminders;
use crate::{
    entities::message::Message,
    features::{
        render::{self, Renderer},
        transport,
    },
    pages::mailbox,
};
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use gds::{app::Gds, service::task_manager::Supervisor};
use std::{io::Write, path::PathBuf, rc::Rc};

#[derive(Parser)]
#[command(
    name = "gds-mail",
    about = "GDS Mail desktop client",
    version,
    long_version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GDS_BUILD_TAG"), ")"),
    subcommand_precedence_over_arg = true
)]
struct Arguments {
    /// Use this saved account profile.
    #[arg(long, global = true, value_name = "PROFILE_ID")]
    account: Option<uuid::Uuid>,
    /// Write an inert HTML copy of a local message to stdout.
    #[arg(long, value_name = "FILE.eml", conflicts_with = "files")]
    export_html: Option<PathBuf>,
    /// Start with this account's cached inbox without contacting the server.
    #[arg(long, conflicts_with_all = ["files", "export_html"])]
    offline: bool,
    /// Open this build in its own process when another desktop instance is running.
    #[arg(long, conflicts_with = "export_html")]
    new_instance: bool,
    /// Open EML paths, local file URIs or editable mailto links.
    #[arg(value_name = "FILE_OR_URI")]
    files: Vec<PathBuf>,
    #[command(subcommand)]
    operation: Option<Operation>,
}

#[derive(Subcommand)]
enum Operation {
    /// Show the selected JMAP account’s Mail and Submission capabilities without sending.
    JmapSession,
    /// Check delegated Exchange Online mail access and report OAuth scope permissions.
    GraphSession,
    /// Check the on-premises EWS service and its effective Inbox rights.
    EwsSession,
    /// Protect or inspect MIME and manage OpenPGP keys.
    #[command(subcommand)]
    Protection(protection::Command),
    /// Manage this account’s S/MIME certificates.
    #[command(subcommand)]
    Smime(smime::Command),
    /// Manage authorized Nextcloud file services and draft share links.
    #[command(subcommand)]
    Cloud(cloud::Command),
    /// Review local calendar events and respond to an invitation in the selected mailbox.
    #[command(subcommand)]
    Meetings(meetings::Command),
    /// Back up or restore the entire local mail profile.
    #[command(subcommand)]
    Backup(backup::Command),
    /// Manage local editable drafts and reconcile them with the mapped IMAP drafts folder.
    #[command(subcommand)]
    ServerDrafts(server_drafts::Command),
    /// Set local connection logging or preview a privacy-preserving diagnostic report.
    #[command(subcommand)]
    Diagnostics(diagnostics::Command),
    /// Preview or import mail folders, Thunderbird profiles and local contacts.
    #[command(subcommand)]
    Migrate(migrate::Command),
    /// Manage local contacts and account-scoped recipient suggestions.
    #[command(subcommand)]
    Contacts(contacts::Command),
    /// Manage long-term local mail folders, original files and archive snapshots.
    #[command(subcommand)]
    Archive(archive::Command),
    /// Manage POP3-only archive sources, downloads and reviewed server deletions.
    #[command(subcommand)]
    Pop3(pop3::Command),
    /// Manage saved mail accounts and their desktop keyring credentials.
    #[command(subcommand)]
    Accounts(accounts::Action),
    /// Manage sender addresses, signatures, reply destinations and SMTP envelope senders.
    #[command(subcommand)]
    Identities(identities::Command),
    /// Snooze mail or follow up until a referenced reply arrives.
    #[command(subcommand)]
    Reminders(reminders::Command),
    /// Queue and replay mailbox actions, or manage server folders.
    #[command(subcommand)]
    Actions(actions::Command),
    /// Manage local incoming rules, preview matching messages and confirm a saved run.
    #[command(subcommand)]
    Rules(rules::Command),
    /// Edit, validate, activate and roll back server-side Sieve filters.
    #[command(subcommand)]
    Sieve(sieve::Command),
    /// Train the account's local junk filter and recover quarantine originals.
    #[command(subcommand)]
    Junk(junk::Command),
    /// Monitor incoming mail, inspect per-folder activity, and change push or polling.
    #[command(subcommand)]
    Sync(sync::Command),
    /// Configure offline downloads, time windows and cache budgets.
    #[command(subcommand)]
    Download(download::Command),
    /// Inspect local storage, repair search or read the server quota.
    #[command(subcommand)]
    Storage(storage::Command),
    /// Inspect, retry, or reconcile durable outgoing mail.
    Outbox {
        #[command(subcommand)]
        command: outbox::Command,
    },
    /// List cached inboxes for enabled accounts with their source identities and unread count.
    Unified {
        #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u16).range(1..=200))]
        limit: u16,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Search decoded senders, subjects and bodies in the offline mail cache.
    Search {
        #[arg(default_value = "")]
        phrase: String,
        #[command(flatten)]
        filters: search::Fields,
        /// Limit the search to this mailbox name.
        #[arg(long)]
        folder: Option<String>,
        /// Search all locally cached accounts instead of the configured account.
        #[arg(long)]
        all_accounts: bool,
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u16).range(1..=200))]
        limit: u16,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// Add live IMAP results, reporting the folders searched and any cache fallback.
        #[arg(long)]
        server: bool,
        /// Return the cache fallback of --server without opening a connection.
        #[arg(long, requires = "server")]
        cached: bool,
        /// Maximum number of matching summaries fetched per server folder, newest UID first.
        #[arg(long, default_value_t=200, value_parser=clap::value_parser!(u16).range(1..=2000))]
        server_limit: u16,
        /// Regenerate the selected scope's index from the saved MIME first.
        #[arg(long)]
        rebuild: bool,
    },
    /// Write the newest displayable message in the INBOX window as original MIME.
    Receive {
        /// Use the saved INBOX without connecting to the server.
        #[arg(long)]
        cached: bool,
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// Download a specific original message by its stable identity.
        #[arg(long, requires = "uid_validity")]
        uid: Option<u32>,
        #[arg(long, requires = "uid")]
        uid_validity: Option<u32>,
    },
    /// List IMAP folders, including hierarchy delimiters and selectability, as JSON.
    Folders {
        #[arg(long)]
        cached: bool,
    },
    /// Subscribe to a listed IMAP mailbox.
    Subscribe {
        #[arg(long)]
        folder: String,
    },
    /// Unsubscribe while retaining the mailbox and its cached messages.
    Unsubscribe {
        #[arg(long)]
        folder: String,
    },
    /// Remove downloaded message bodies for this account and folder. Keep the saved headers.
    ClearBodies {
        #[arg(long)]
        folder: String,
    },
    /// List a bounded page of message headers as JSON.
    Headers {
        #[arg(long, default_value = "INBOX")]
        folder: String,
        /// Show messages with UIDs below this exclusive cursor.
        #[arg(long)]
        before: Option<u32>,
        #[arg(long)]
        cached: bool,
    },
    /// Submit a message through the configured SMTP account.
    Send {
        /// Send with this configured identity (defaults to the account’s primary address).
        #[arg(long)]
        identity: Option<uuid::Uuid>,
        /// Persist an immutable snapshot without contacting the server.
        #[arg(long)]
        queue: bool,
        /// Hold until a local wall time or RFC 3339 instant; the next online client delivers missed schedules.
        #[arg(long,conflicts_with_all=["queue","undo"])]
        send_at: Option<String>,
        /// Wait ten seconds before SMTP submission, with cancellation available in the outbox.
        #[arg(long, conflicts_with = "queue")]
        undo: bool,
        #[arg(long, value_enum, default_value = "open-pgp")]
        scheme: crate::entities::protection::Scheme,
        #[arg(long)]
        sign: bool,
        #[arg(long)]
        encrypt: bool,
        /// Attach a file (repeat for multiple files).
        #[arg(long = "attach", value_name = "FILE")]
        attachments: Vec<PathBuf>,
        #[arg(long, default_value = "")]
        to: String,
        #[arg(long, default_value = "")]
        cc: String,
        #[arg(long, default_value = "")]
        bcc: String,
        #[arg(long)]
        subject: String,
        #[arg(long)]
        body_file: PathBuf,
        #[arg(long)]
        html_file: Option<PathBuf>,
    },
}

fn operate(operation: Operation, account: &transport::Account, offline: bool) -> Result<()> {
    match operation {
        Operation::Protection(command) => return protection::run(account, command),
        Operation::Smime(command) => return smime::run(account, command),
        Operation::Cloud(command) => return cloud::run(account, command),
        Operation::Backup(command) => return backup::run(command),
        Operation::Meetings(command) => meetings::run(account, command, offline)?,
        Operation::Diagnostics(command) => diagnostics::run(command, || Ok(account.clone()))?,
        Operation::Contacts(command) => contacts::run(account, command)?,
        Operation::Migrate(command) => migrate::run(command)?,
        Operation::Archive(command) => archive::run(command, || Ok(account.clone()))?,
        Operation::Pop3(command) => pop3::run(command)?,
        Operation::Identities(command) => identities::run(account, command)?,
        Operation::EwsSession => println!(
            "{}",
            serde_json::to_string_pretty(&transport::ews::session(account)?)?
        ),
        Operation::GraphSession => println!(
            "{}",
            serde_json::to_string_pretty(&transport::graph::session(account)?)?
        ),
        Operation::JmapSession => println!(
            "{}",
            serde_json::to_string_pretty(&transport::jmap::session(account)?)?
        ),
        Operation::Accounts(action) => accounts::run(action)?,
        Operation::Sync(command) => sync::run(account, command)?,
        Operation::Storage(command) => storage::run(account, command)?,
        Operation::Download(command) => download::run(account, command)?,
        Operation::Rules(command) => rules::run(account, command)?,
        Operation::Sieve(command) => sieve::run(account, command)?,
        Operation::Junk(command) => junk::run(account, command)?,
        Operation::Reminders(command) => reminders::run(account, command)?,
        Operation::ServerDrafts(command) => server_drafts::run(account, command)?,
        Operation::Actions(command) => actions::run(account, command)?,
        Operation::Outbox { command } => outbox::run(account, command)?,
        Operation::Unified { limit, offset } => {
            use crate::entities::saved_search::{Definition, Origin};
            use crate::features::search;
            let query = Definition {
                phrase: String::new(),
                criteria: Default::default(),
                origin: Origin::All {
                    folder: Some("INBOX".into()),
                },
            };
            let page = search::page(&query, true, limit.into(), offset, false, |_| true)?;
            let mut out = std::io::stdout().lock();
            serde_json::to_writer(
                &mut out,
                &serde_json::json!({"unread":page.unread,"sources":page.names,"messages":page.hits}),
            )?;
            writeln!(out)?;
        }
        Operation::Search {
            phrase,
            filters,
            folder,
            all_accounts,
            server,
            cached,
            server_limit,
            limit,
            offset,
            rebuild,
        } => {
            use crate::features::search::{Scope, find};
            let criteria = filters.criteria();
            let folder = folder.map(|name| {
                if name.eq_ignore_ascii_case("INBOX") {
                    "INBOX".into()
                } else {
                    name
                }
            });
            if server {
                use crate::entities::saved_search::{Definition, Origin};
                use crate::features::search::{page_with_server, server};
                let origin = if all_accounts {
                    Origin::All { folder }
                } else {
                    Origin::Account {
                        profile: account.profile_key()?,
                        folder,
                    }
                };
                let query = Definition {
                    origin,
                    criteria,
                    phrase,
                };
                let snapshot = server::collect(&query, cached, server_limit.into(), || true)?;
                let page = page_with_server(
                    &query,
                    false,
                    limit.into(),
                    offset,
                    rebuild,
                    &snapshot,
                    |_| true,
                )?;
                let mut out = std::io::stdout().lock();
                serde_json::to_writer(
                    &mut out,
                    &serde_json::json!({"hits":page.hits,"server":snapshot}),
                )?;
                writeln!(out)?;
                return Ok(());
            }
            let scope = Scope {
                accounts: (!all_accounts)
                    .then(|| account.incoming_key().map(|key| vec![key]))
                    .transpose()?,
                folder,
                filters: criteria.filters()?,
                list: false,
            };
            let hits = find(&phrase, &scope, limit.into(), offset, rebuild, |p| {
                if rebuild {
                    eprintln!("{}/{}", p.done, p.pending);
                }
                true
            })?;
            let mut out = std::io::stdout().lock();
            serde_json::to_writer(&mut out, &hits)?;
            writeln!(out)?;
        }
        Operation::Folders { cached } => {
            serde_json::to_writer_pretty(
                std::io::stdout().lock(),
                &transport::folders(account, !cached)?,
            )?;
        }
        Operation::Subscribe { folder } => {
            transport::set_subscription(account, &folder, true)?;
        }
        Operation::Unsubscribe { folder } => {
            transport::set_subscription(account, &folder, false)?;
        }
        Operation::ClearBodies { folder } => {
            println!("{}", transport::clear_bodies(account, &folder)?);
        }
        Operation::Headers {
            folder,
            before,
            cached,
        } => {
            let page = if cached {
                transport::page(account, &folder, before, false)?
                    .context("No saved mailbox for this account")?
            } else {
                transport::refresh_folder(account, &folder, before)?
            };
            let messages: Vec<_> = page
                .messages
                .iter()
                .map(|m| {
                    serde_json::json!({
                        "uid": m.remote_id.map(|(_, uid)| uid),
                        "local_id": m.local_id,
                        "message_id": m.message_id,
                        "from": m.from,
                        "subject": m.subject,
                        "body_cached": m.body_cached,
                        "flags": m.flags,
                        "labels": m.labels,
                    })
                })
                .collect();
            serde_json::to_writer_pretty(
                std::io::stdout().lock(),
                &serde_json::json!({
                    "folder":folder,"uid_validity":page.uid_validity,"total":page.mailbox_count,
                    "before":page.next_before,"messages":messages,"unavailable_pins":page.unavailable_pins
                }),
            )?;
        }
        Operation::Receive {
            cached,
            folder,
            uid,
            uid_validity,
        } => {
            let raw = if let Some(uid) = uid {
                let epoch = uid_validity.context("--uid requires --uid-validity")?;
                transport::body(account, &folder, epoch, uid, !cached)?
            } else {
                let page = if cached {
                    transport::page(account, &folder, None, false)?
                        .context("No saved mailbox for this account")?
                } else {
                    transport::refresh_folder(account, &folder, None)?
                };
                page.messages
                    .into_iter()
                    .find(|m| m.body_cached)
                    .context("No displayable message with cached body on this page")?
                    .raw
                    .to_vec()
            };
            std::io::stdout().lock().write_all(&raw)?;
        }
        Operation::Send {
            scheme,
            sign,
            encrypt,
            identity,
            queue,
            send_at,
            undo,
            attachments,
            to,
            cc,
            bcc,
            subject,
            body_file,
            html_file,
        } => {
            let plain = std::fs::read_to_string(body_file)?;
            let html = html_file.map(std::fs::read_to_string).transpose()?;
            let attachments = attachments
                .iter()
                .map(|path| {
                    use base64::Engine;
                    let a = crate::entities::attachment::Attachment::snapshot(path, |_, _| {})?;
                    Ok::<_, anyhow::Error>(crate::entities::attachment::OutgoingAttachment {
                        cid: None,
                        name: a.name,
                        mime: a.mime,
                        content: base64::engine::general_purpose::STANDARD
                            .encode(a.bytes.as_deref().context("Missing attachment bytes")?),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let book = crate::features::identities::book(account)?;
            let identity = book
                .list()?
                .into_iter()
                .find(|i| i.id == identity.unwrap_or_default())
                .context("Unknown sender identity")?;
            let message = transport::Outgoing {
                protection: crate::entities::protection::Protection {
                    scheme,
                    sign,
                    encrypt,
                },
                identity: Some(identity),
                to,
                cc,
                bcc,
                subject,
                plain,
                html,
                attachments,
                thread: Default::default(),
            };
            if undo || send_at.is_some() {
                use crate::entities::outbox::schedule::{Choice, Plan};
                let choice = match send_at {
                    Some(t) => Choice::At(Plan::from_cli(&t)?),
                    None => Choice::Undo,
                };
                println!(
                    "{}",
                    serde_json::to_string(&transport::queue_with_choice(
                        account, &message, None, choice
                    )?)?
                );
            } else if queue {
                println!(
                    "{}",
                    serde_json::to_string(&transport::queue_message(account, &message, None)?)?
                );
            } else {
                outbox::submitted(&transport::send_message(account, &message)?)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn run(samples: &[&[u8]]) -> Result<()> {
    let args = Arguments::parse();
    anyhow::ensure!(
        args.operation.is_none()
            || (args.files.is_empty()
                && args.export_html.is_none()
                && !args.offline
                && !args.new_instance),
        "Use a subcommand on its own, or open EML files and the desktop with its startup options"
    );
    if let Some(path) = args.export_html {
        let message = Message::load(&path)?;
        let doc = render::document(&message.raw, false)?;
        std::io::stdout().lock().write_all(doc.as_bytes())?;
        return Ok(());
    }
    let activate = !matches!(&args.operation, Some(Operation::Backup(command)) if !matches!(command, backup::Command::Activate));
    let _profile_session = crate::features::backup::session(activate)?;
    if let Some(Operation::Backup(command)) = args.operation {
        return backup::run(command);
    }
    if let Some(Operation::Diagnostics(command)) = args.operation {
        return diagnostics::run(command, || transport::Account::start(args.account));
    }
    if let Some(Operation::Pop3(command)) = args.operation {
        anyhow::ensure!(
            args.account.is_none(),
            "POP3 commands take a POP3 source ID directly"
        );
        return pop3::run(command);
    }
    if let Some(Operation::Migrate(command)) = args.operation {
        return migrate::run(command);
    }
    if let Some(Operation::Archive(command)) = args.operation {
        return archive::run(command, || transport::Account::start(args.account));
    }
    if let Some(Operation::Accounts(action)) = args.operation {
        return accounts::run(action);
    }
    if let Some(operation) = args.operation {
        return operate(
            operation,
            &transport::Account::start(args.account)?,
            args.offline,
        );
    }

    let uris = crate::entities::desktop::uris(&args.files)?;
    let request = crate::entities::desktop::initial(&uris)?;
    let supervisor = Supervisor::new(false)?;
    let instance = if args.new_instance || !samples.is_empty() {
        desktop::Instance::Standalone
    } else {
        supervisor.block_on(desktop::connect(
            &uris,
            &request,
            !args.offline && args.account.is_none(),
        ))??
    };
    let (_bus, receiver) = match instance {
        desktop::Instance::Forwarded => return Ok(()),
        desktop::Instance::Owner(bus, receiver) => (Some(bus), Some(receiver)),
        desktop::Instance::Standalone => (None, None),
    };
    let account = transport::Account::start(args.account)?;
    let display = crate::features::workspace::display::load().unwrap_or_else(|error| {
        eprintln!("Cannot load mail display preferences: {error:#}");
        Default::default()
    });
    let language = display.language();
    let catalog = crate::shared::i18n::catalog(language)?;
    let title = catalog.text("mail-title").unwrap_or("GDS Mail").to_owned();
    let tasks = supervisor.scope();
    supervisor.block_on(display.theme().prime_session())?;
    let renderer = Renderer::new(tasks.clone());
    if let Err(error) = supervisor.block_on_named("Start mail renderer", renderer.warm_up())? {
        eprintln!("{error:#}");
    }
    let local = Rc::new(
        samples
            .iter()
            .map(|raw| Message::parse(raw))
            .collect::<Result<Vec<_>>>()?,
    );
    let window_renderer = renderer.clone();
    // The Wayland backend can return an error when its compositor exits before delivering hooks.
    let checkpoints = crate::features::draft::checkpoints::Checkpoints::default();
    let app_checkpoints = checkpoints.clone();
    let result = zgui::app()
        .without_primary_window()
        .with_exit_policy(zgui::runtime::ExitPolicy::Explicit)
        .with_application_id("io.github.GanDesktop.Mail")
        .with_stylesheet(concat!(
            include_str!("pages/mailbox/document.css"),
            "\n",
            include_str!("pages/mailbox/document/receipts.css"),
            "\n",
            include_str!("pages/mailbox/document/calendar.css"),
            "\n",
            include_str!("pages/mailbox/compose.css"),
            "\n",
            include_str!("pages/mailbox/chrome.css"),
            "\n",
            include_str!("pages/mailbox/inbox.css"),
            "\n",
            include_str!("pages/mailbox/conversations.css"),
            "\n",
            include_str!("pages/mailbox/accounts.css"),
            "\n",
            include_str!("pages/mailbox/contacts.css"),
            "\n",
            include_str!("pages/mailbox/migration.css"),
            "\n",
            include_str!("pages/mailbox/archive.css"),
            "\n",
            include_str!("pages/mailbox/organize.css")
        ))
        .with_context(move || {
            let gds = Gds::install_process(tasks);
            gds.i18n().install_catalog(catalog);
            if let Err(error) = crate::features::workspace::display::install(display) {
                eprintln!("{error:#}");
            }
            gds.appearance().motion().follow_system();
            let host = mailbox::desktop::Host::new(
                title,
                window_renderer,
                account,
                args.offline,
                receiver.is_some(),
                app_checkpoints,
            );
            host.start(request, receiver, local);
        })
        .run(|| ());
    let saved = checkpoints.flush();
    drop(renderer);
    supervisor.shutdown();
    saved?;
    result.map_err(|error| anyhow::anyhow!(error.to_string()))
}
