mod html;
mod message;
mod reader;
#[cfg(test)]
mod tests;

use anyhow::Context;
use clap::Parser;
use gds::{
    app::Gds,
    appearance::theme::{Appearance, ModePreference, Source},
    i18n::{Catalog, Language},
    service::task_manager::Supervisor,
};
use message::Message;
use std::{path::PathBuf, rc::Rc};

#[derive(Parser)]
#[command(about = "Read local EML files or the bundled HTML mail samples")]
struct Arguments {
    /// Open local messages instead of the three included examples.
    #[arg(value_name = "FILE.eml")]
    files: Vec<PathBuf>,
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
    let messages: Vec<_> = if args.files.is_empty() {
        [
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
        .run(move || reader::workspace(messages.clone()));
    supervisor.shutdown();
    result.map_err(|error| anyhow::anyhow!(error.to_string()))
}
