use crate::features::{calendar::dav, transport::Account};
use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::io::Read;
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Change {
    Move,
    Cancel,
    Alarm,
}
#[derive(Subcommand)]
pub(crate) enum Command {
    List,
    /// Read the collection password from stdin. Leave empty for a public calendar.
    Add {
        #[arg(long)]
        name: String,
        #[arg(long)]
        url: String,
        #[arg(long, default_value = "")]
        login: String,
    },
    Events {
        id: String,
    },
    Sync {
        id: String,
    },
    /// Verify a replacement password from stdin, then store it in the keyring.
    Reconnect {
        id: String,
    },
    Forget {
        id: String,
    },
    Edit {
        id: String,
        #[arg(long)]
        href: String,
        #[arg(long)]
        rid: String,
        #[arg(long)]
        etag: String,
        #[arg(value_enum)]
        change: Change,
        #[arg(default_value = "")]
        value: String,
    },
    /// Check and claim due display alarms. Offline mode uses cached calendars.
    Due,
}
fn secret() -> Result<String> {
    let mut value = String::new();
    std::io::stdin().take(65537).read_to_string(&mut value)?;
    ensure!(value.len() <= 65536, "Password input is too long");
    Ok(value.trim_end_matches(['\r', '\n']).into())
}
pub(super) fn run(a: &Account, cmd: Command, offline: bool) -> Result<Value> {
    ensure!(
        !offline
            || matches!(
                cmd,
                Command::List | Command::Events { .. } | Command::Due | Command::Forget { .. }
            ),
        "Go online to access the calendar server"
    );
    Ok(match cmd {
        Command::List => json!(dav::sources(a)?),
        Command::Add { name, url, login } => json!(dav::add(a, &name, &url, &login, &secret()?)?),
        Command::Events { id } => {
            let (snap, denied) = dav::cached(a, &id)?;
            json!({"snapshot":snap,"denied":denied})
        }
        Command::Sync { id } => {
            dav::refresh(a, &id, None)?;
            json!(true)
        }
        Command::Reconnect { id } => {
            dav::refresh(a, &id, Some(&secret()?))?;
            json!(true)
        }
        Command::Forget { id } => {
            dav::forget(a, &id)?;
            json!(true)
        }
        Command::Edit {
            id,
            href,
            rid,
            etag,
            change,
            value,
        } => {
            let (snapshot, _) = dav::cached(a, &id)?;
            let e = snapshot
                .rows
                .iter()
                .find(|e| e.href == href && e.rid == rid && e.etag == etag)
                .context("The selected version is no longer current; refresh the calendar")?;
            dav::edit(
                a,
                &id,
                e,
                match change {
                    Change::Move => "move",
                    Change::Cancel => "cancel",
                    Change::Alarm => "alarm",
                },
                &value,
            )?;
            json!(true)
        }
        Command::Due => json!(dav::due(a, !offline)?),
    })
}
