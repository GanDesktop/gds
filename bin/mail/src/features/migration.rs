//! Plan a read-only migration, then apply exactly the reviewed source items to local stores.
mod cards;
mod mailstores;

use anyhow::{Result, ensure};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Maildir,
    Thunderbird,
    Vcard,
    Csv,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MailKind {
    Maildir,
    Thunderbird,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContactKind {
    Vcard,
    Csv,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CsvMap {
    pub name: String,
    pub emails: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub kind: Kind,
    pub source: PathBuf,
    pub prefix: String,
    pub csv: CsvMap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    New,
    Existing,
    Duplicate,
    Conflict,
    Unsupported,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PreviewRow {
    pub source: String,
    pub target: String,
    pub state: State,
    pub detail: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Report {
    pub completed: usize,
    pub skipped: Vec<(String, String)>,
    pub failures: Vec<(String, String)>,
    pub cancelled: bool,
}

#[derive(Clone, Debug)]
enum Items {
    Mail(mailstores::Plan),
    Contacts(cards::Plan),
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub rows: Vec<PreviewRow>,
    items: Items,
}

pub(crate) fn preview(options: &Options, running: &dyn Fn() -> bool) -> Result<Plan> {
    ensure!(
        !options.source.as_os_str().is_empty(),
        "Choose a migration source"
    );
    let (items, rows) = match options.kind {
        Kind::Maildir | Kind::Thunderbird => {
            let kind = if options.kind == Kind::Maildir {
                MailKind::Maildir
            } else {
                MailKind::Thunderbird
            };
            let (items, rows) =
                mailstores::preview(kind, &options.source, &options.prefix, running)?;
            (Items::Mail(items), rows)
        }
        Kind::Vcard | Kind::Csv => {
            let kind = if options.kind == Kind::Vcard {
                ContactKind::Vcard
            } else {
                ContactKind::Csv
            };
            let (items, rows) = cards::preview(kind, &options.source, &options.csv, running)?;
            (Items::Contacts(items), rows)
        }
    };
    ensure!(running(), "Migration preview cancelled");
    Ok(Plan { rows, items })
}

pub(crate) fn apply(plan: &Plan, running: &dyn Fn() -> bool) -> Result<Report> {
    match &plan.items {
        Items::Mail(items) => mailstores::apply(items, running),
        Items::Contacts(items) => cards::apply(items, running),
    }
}
