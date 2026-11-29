use crate::features::transport::{
    Account,
    rules::{self, Definition, Effect},
};
use anyhow::{Context, Result};
use clap::Subcommand;
use serde_json::{Value, to_value};
#[derive(Subcommand)]
pub(crate) enum Command {
    List,
    /// Add a rule or replace one by --id. Enabled rules run on later INBOX deliveries.
    Save {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        sender: String,
        #[arg(long, default_value = "")]
        recipient: String,
        #[arg(long, default_value = "")]
        subject: String,
        #[arg(long)]
        any: bool,
        #[arg(long)]
        stop: bool,
        #[arg(long)]
        disabled: bool,
        #[arg(long, required_unless_present = "tag", conflicts_with = "tag")]
        move_to: Option<String>,
        #[arg(long)]
        tag: Option<String>,
    },
    /// Set one-based priority.
    Position {
        id: String,
        position: usize,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    Delete {
        id: String,
    },
    /// Match saved headers in this folder; returns a confirmation ID.
    Preview {
        #[arg(long, default_value = "INBOX")]
        folder: String,
    },
    /// Apply the exact preview. --queue keeps moves pending until the next connection.
    Apply {
        id: String,
        #[arg(long)]
        queue: bool,
    },
    History,
}
pub(crate) fn run(account: &Account, c: Command) -> Result<()> {
    let output = match c {
        Command::List => to_value(rules::list(account)?)?,
        Command::Save {
            id,
            name,
            sender,
            recipient,
            subject,
            any,
            stop,
            disabled,
            move_to,
            tag,
        } => {
            let action = if let Some(tag) = tag {
                Effect::Tag(tag)
            } else {
                Effect::Move(move_to.context("Missing destination")?)
            };
            to_value(rules::save(
                account,
                id.as_deref(),
                Definition {
                    name,
                    sender,
                    recipient,
                    subject,
                    any,
                    stop,
                    action,
                },
                !disabled,
            )?)?
        }
        Command::Position { id, position } => {
            rules::position(account, &id, position)?;
            Value::Null
        }
        Command::Enable { ref id } | Command::Disable { ref id } => {
            let r = rules::list(account)?
                .into_iter()
                .find(|r| r.id == *id)
                .context("Unknown rule")?;
            to_value(rules::save(
                account,
                Some(id),
                r.definition,
                matches!(c, Command::Enable { .. }),
            )?)?
        }
        Command::Delete { id } => {
            rules::delete(account, &id)?;
            Value::Null
        }
        Command::Preview { folder } => to_value(rules::preview(account, &folder)?)?,
        Command::Apply { id, queue } => to_value(rules::apply(account, &id, !queue)?)?,
        Command::History => to_value(rules::history(account)?)?,
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
