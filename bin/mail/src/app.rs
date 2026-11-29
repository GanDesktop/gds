#[cfg(test)]
mod tests;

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
use gds::{
    app::Gds,
    i18n::{Catalog, Language},
    service::task_manager::Supervisor,
};
use std::{io::Write, path::PathBuf, rc::Rc};

#[derive(Parser)]
#[command(
    about = "GDS Mail desktop client",
    args_conflicts_with_subcommands = true
)]
struct Arguments {
    /// Write an inert HTML copy of a local message to stdout.
    #[arg(long, value_name = "FILE.eml", conflicts_with = "files")]
    export_html: Option<PathBuf>,
    /// Start with this account's cached inbox without contacting the server.
    #[arg(long, conflicts_with_all = ["files", "export_html"])]
    offline: bool,
    /// Open local messages instead of the account inbox.
    #[arg(value_name = "FILE.eml")]
    files: Vec<PathBuf>,
    #[command(subcommand)]
    operation: Option<Operation>,
}

#[derive(Subcommand)]
enum Operation {
    /// Search decoded senders, subjects and bodies in the offline mail cache.
    Search {
        phrase: String,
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

fn operate(operation: Operation) -> Result<()> {
    match operation {
        Operation::Search {
            phrase,
            folder,
            all_accounts,
            limit,
            offset,
            rebuild,
        } => {
            use crate::features::search::{Scope, find};
            let scope = Scope {
                account: (!all_accounts)
                    .then(transport::configured_account_key)
                    .transpose()?,
                folder,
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
            serde_json::to_writer_pretty(std::io::stdout().lock(), &transport::folders(!cached)?)?;
        }
        Operation::Subscribe { folder } => {
            transport::set_subscription(&folder, true)?;
        }
        Operation::Unsubscribe { folder } => {
            transport::set_subscription(&folder, false)?;
        }
        Operation::ClearBodies { folder } => {
            println!("{}", transport::clear_bodies(&folder)?);
        }
        Operation::Headers {
            folder,
            before,
            cached,
        } => {
            let page = if cached {
                transport::page(&folder, before, false)?
                    .context("No saved mailbox for this account")?
            } else {
                transport::refresh_folder(&folder, before)?
            };
            let messages:Vec<_>=page.messages.iter().map(|m| serde_json::json!({
                "uid":m.remote_id.map(|(_,u)|u), "from":m.from,"subject":m.subject,"body_cached":m.body_cached
            })).collect();
            serde_json::to_writer_pretty(
                std::io::stdout().lock(),
                &serde_json::json!({
                    "folder":folder,"uid_validity":page.uid_validity,"total":page.mailbox_count,
                    "before":page.next_before,"messages":messages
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
                transport::body(&folder, epoch, uid, !cached)?
            } else {
                let page = if cached {
                    transport::page(&folder, None, false)?
                        .context("No saved mailbox for this account")?
                } else {
                    transport::refresh_folder(&folder, None)?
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
            to,
            cc,
            bcc,
            subject,
            body_file,
            html_file,
        } => {
            let plain = std::fs::read_to_string(body_file)?;
            let html = html_file.map(std::fs::read_to_string).transpose()?;
            transport::send_message(&transport::Outgoing {
                to,
                cc,
                bcc,
                subject,
                plain,
                html,
                attachments: Vec::new(),
                thread: Default::default(),
            })?;
        }
    }
    Ok(())
}

pub(crate) fn run(samples: &[&[u8]]) -> Result<()> {
    let args = Arguments::parse();
    if let Some(path) = args.export_html {
        let message = Message::load(&path)?;
        let doc = render::document(&message.raw, false)?;
        std::io::stdout().lock().write_all(doc.as_bytes())?;
        return Ok(());
    }
    if let Some(operation) = args.operation {
        return operate(operation);
    }

    let account_view = args.files.is_empty() && transport::incoming_configured();
    let local: Vec<Message> = if args.files.is_empty() && !account_view {
        samples
            .iter()
            .map(|raw| Message::parse(raw))
            .collect::<Result<_>>()?
    } else {
        args.files
            .iter()
            .map(|p| Message::load(p).with_context(|| p.display().to_string()))
            .collect::<Result<_>>()?
    };
    let language = Language::detect();
    let resource = match language {
        Language::English => concat!(
            include_str!("shared/i18n/en-US.ftl"),
            "\n",
            include_str!("shared/i18n/compose-en.ftl")
        ),
        Language::Chinese => concat!(
            include_str!("shared/i18n/zh-CN.ftl"),
            "\n",
            include_str!("shared/i18n/compose-zh.ftl")
        ),
    };
    let catalog = Catalog::new(language, &[resource])?;
    let title = catalog.text("mail-title").unwrap_or("GDS Mail").to_owned();
    let supervisor = Supervisor::new(false)?;
    let tasks = supervisor.scope();
    let renderer = Renderer::new(tasks.clone());
    if let Err(error) = supervisor.block_on_named("Start mail renderer", renderer.warm_up())? {
        eprintln!("{error:#}");
    }
    let local = Rc::new(local);
    let window_renderer = renderer.clone();
    let result = zgui::app()
        .with_application_id("io.github.GanDesktop.Mail")
        .with_title(title.as_str())
        .with_size(
            gds::ui::window::INITIAL_WIDTH,
            gds::ui::window::INITIAL_HEIGHT,
        )
        // All three sheets are loaded together so hidden panes stay hidden during view switches.
        .with_stylesheet(concat!(
            include_str!("pages/mailbox/document.css"),
            "\n",
            include_str!("pages/mailbox/compose.css"),
            "\n",
            include_str!("pages/mailbox/chrome.css")
        ))
        .with_context(move || {
            let gds = Gds::install_process(tasks);
            gds.i18n().install_catalog(catalog);
            let appearance = gds::appearance::theme::Appearance::default();
            if let Err(error) = gds.appearance().theme().apply(&appearance).or_else(|_| {
                gds.appearance()
                    .theme()
                    .apply(&appearance.builtin_fallback())
            }) {
                eprintln!("{error}");
            }
            if let Err(error) = gds.appearance().typography().apply(&Default::default()) {
                eprintln!("{error}");
            }
        })
        .run(move || {
            mailbox::workspace(
                local.clone(),
                account_view,
                args.offline,
                window_renderer.clone(),
            )
        });
    drop(renderer);
    supervisor.shutdown();
    result.map_err(|error| anyhow::anyhow!(error.to_string()))
}
