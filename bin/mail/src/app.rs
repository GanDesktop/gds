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
    /// Write the newest displayable message in the INBOX window as original MIME.
    Receive {
        /// Use the saved INBOX without connecting to the server.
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
        Operation::Receive { cached: true } => {
            let page = transport::load_cached(None)?.context("No saved INBOX for this account")?;
            let latest = page
                .messages
                .first()
                .context("No displayable message on the latest cached page")?;
            std::io::stdout().lock().write_all(&latest.raw)?;
        }
        Operation::Receive { cached: false } => {
            let inbox = transport::synchronize()?;
            let latest = inbox
                .messages
                .into_iter()
                .find(|m| Message::parse(&m.raw).is_ok())
                .context("INBOX contains no displayable message within the fetch limit")?;
            std::io::stdout().lock().write_all(&latest.raw)?;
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
        Language::English => include_str!("shared/i18n/en-US.ftl"),
        Language::Chinese => include_str!("shared/i18n/zh-CN.ftl"),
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
