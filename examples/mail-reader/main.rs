mod compose;
mod engine;
mod html;
mod mailbox;
mod message;
mod presentation;
mod reader;
#[cfg(test)]
mod tests;
mod transport;
mod view_protocol;
mod webview;

use anyhow::Context;
use clap::{Parser, Subcommand};
use gds::{
    app::Gds,
    appearance::theme::{Appearance, ModePreference, Source},
    i18n::{Catalog, Language},
    service::task_manager::Supervisor,
};
use message::Message;
use std::{io::Write, path::PathBuf, rc::Rc};

#[derive(Parser)]
#[command(
    about = "GDS mail with IMAP, SMTP and Servo document rendering",
    args_conflicts_with_subcommands = true
)]
struct Arguments {
    /// Print an inert HTML copy of the selected message.
    #[arg(long, value_name = "FILE.eml", conflicts_with = "files")]
    export_html: Option<PathBuf>,
    /// Open local messages instead of starting in the configured inbox.
    #[arg(value_name = "FILE.eml")]
    files: Vec<PathBuf>,
    #[command(subcommand)]
    operation: Option<Operation>,
}

#[derive(Subcommand)]
enum Operation {
    /// Write the newest displayable INBOX message to standard output as original MIME.
    Receive,
    /// Submit one message through the configured SMTP account.
    Send {
        #[arg(long)]
        to: String,
        #[arg(long)]
        subject: String,
        #[arg(long)]
        body_file: PathBuf,
        #[arg(long)]
        html_file: Option<PathBuf>,
    },
}

fn operate(operation: Operation) -> anyhow::Result<()> {
    match operation {
        Operation::Receive => {
            let inbox = transport::fetch_inbox()?;
            let message = inbox
                .messages
                .into_iter()
                .find(|m| Message::parse(m).is_ok())
                .context("INBOX contains no displayable message within the fetch limit")?;
            std::io::stdout().lock().write_all(&message)?;
            Ok(())
        }
        Operation::Send {
            to,
            subject,
            body_file,
            html_file,
        } => {
            let plain = std::fs::read_to_string(body_file)?;
            let html = html_file.map(std::fs::read_to_string).transpose()?;
            transport::send_message(&transport::Outgoing {
                to,
                subject,
                plain,
                html,
            })
        }
    }
}

fn theme(dark: bool) -> Appearance {
    Appearance {
        source: Source::Builtin,
        mode: if dark {
            ModePreference::Dark
        } else {
            ModePreference::Light
        },
        ..Appearance::default()
    }
}

fn main() -> anyhow::Result<()> {
    let args = Arguments::parse();
    if let Some(path) = args.export_html {
        let message = Message::load(&path)?;
        let doc = presentation::document(&message.raw, false)?;
        std::io::stdout().lock().write_all(doc.as_bytes())?;
        return Ok(());
    }
    if let Some(operation) = args.operation {
        return operate(operation);
    }
    let start_inbox = args.files.is_empty() && transport::incoming_configured();
    let messages: Vec<_> = if start_inbox {
        Vec::new()
    } else if args.files.is_empty() {
        [
            include_bytes!("presentation/newsletter.eml").as_slice(),
            include_bytes!("assets/invoice.eml").as_slice(),
            include_bytes!("assets/ticket.eml").as_slice(),
            include_bytes!("assets/review.eml").as_slice(),
        ]
        .into_iter()
        .map(Message::parse)
        .collect::<anyhow::Result<_>>()?
    } else {
        args.files
            .iter()
            .map(|p| Message::load(p).with_context(|| p.display().to_string()))
            .collect::<anyhow::Result<_>>()?
    };
    let messages = Rc::new(messages);
    let language = Language::detect();
    let resource = match language {
        Language::English => include_str!("i18n/en-US.ftl"),
        Language::Chinese => include_str!("i18n/zh-CN.ftl"),
    };
    let catalog = Catalog::new(language, &[resource])?;
    let title = catalog
        .text("mail-title")
        .unwrap_or("Mail reader")
        .to_owned();
    let supervisor = Supervisor::new(false)?;
    let tasks = supervisor.scope();
    let renderer = engine::Renderer::default();
    // Spawn the child now. Its Servo initialization overlaps the first window and IMAP fetch.
    if let Err(error) = supervisor.block_on_named("Start mail renderer", renderer.warm_up())? {
        eprintln!("{error:#}");
    }
    let window_renderer = renderer.clone();
    let result = zgui::app()
        .with_application_id("io.github.GanDesktop.MailReaderDemo")
        .with_title(title.as_str())
        .with_size(1040., 740.)
        .with_stylesheet(include_str!("reader.css"))
        .with_context(move || {
            let gds = Gds::install_process(tasks);
            gds.i18n().install_catalog(catalog);
            if let Err(error) = gds.appearance().theme().apply(&theme(false)) {
                eprintln!("{error}");
            }
        })
        .run(move || mailbox::workspace(messages.clone(), start_inbox, window_renderer.clone()));
    supervisor.shutdown();
    drop(renderer);
    result.map_err(|error| anyhow::anyhow!(error.to_string()))
}
