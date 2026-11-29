use crate::features::transport::{
    Account,
    actions::{self, Action},
};
use anyhow::{Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde::Serialize;
use std::io::{self, Write};

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Kind {
    Read,
    Unread,
    Star,
    Unstar,
    Move,
    Copy,
    Trash,
    Restore,
    Purge,
    EmptyTrash,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Persist changes to exact UIDs. Without --queue, replay them now.
    Apply {
        #[arg(value_enum)]
        kind: Kind,
        #[arg(long)]
        folder: String,
        #[arg(long)]
        epoch: u32,
        #[arg(long, required = true, value_delimiter = ',')]
        uid: Vec<u32>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        queue: bool,
        /// Confirm permanent deletion of only the listed UIDs.
        #[arg(long)]
        confirm: bool,
    },
    List,
    Flush,
    /// Acknowledge an uncertain result after checking both folders. Never resends it.
    Acknowledge {
        id: i64,
    },
    Retry {
        id: i64,
    },
    Create {
        name: String,
    },
    Rename {
        old: String,
        new: String,
    },
    /// Show the exact generation and full UID list for confirming a trash operation.
    Snapshot {
        folder: String,
    },
}
fn show(value: impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &value)?;
    writeln!(out)?;
    Ok(())
}
pub(crate) fn run(account: &Account, command: Command) -> Result<()> {
    match command {
        Command::List => show(actions::action_list(account)?),
        Command::Flush => show(actions::flush_actions(account)?),
        Command::Acknowledge { id } => show(actions::acknowledge_action(account, id)?),
        Command::Retry { id } => show(actions::retry_action(account, id)?),
        Command::Create { name } => show(actions::create_folder(account, &name)?),
        Command::Rename { old, new } => show(actions::rename_folder(account, &old, &new)?),
        Command::Snapshot { folder } => {
            let (epoch, uids) = actions::trash_contents(account, &folder)?;
            show(serde_json::json!({"epoch":epoch,"uids":uids}))
        }
        Command::Apply {
            kind,
            folder,
            epoch,
            uid,
            to,
            queue,
            confirm,
        } => {
            let target = || {
                to.clone()
                    .ok_or_else(|| anyhow::anyhow!("Specify a destination folder with --to"))
            };
            let action = match kind {
                Kind::Read => Action::Seen(true),
                Kind::Unread => Action::Seen(false),
                Kind::Star => Action::Star(true),
                Kind::Unstar => Action::Star(false),
                Kind::Move => Action::Move(target()?),
                Kind::Copy => Action::Copy(target()?),
                Kind::Trash => Action::Trash(target()?),
                Kind::Restore => Action::Restore,
                Kind::EmptyTrash => {
                    ensure!(
                        confirm,
                        "Confirm the captured trash snapshot with --confirm"
                    );
                    Action::EmptyTrash
                }
                Kind::Purge => {
                    ensure!(
                        confirm,
                        "Confirm permanent deletion of the listed UIDs with --confirm"
                    );
                    Action::Purge
                }
            };
            let entries = actions::queue_actions(account, &folder, epoch, &uid, &action)?;
            if queue {
                return show(entries);
            }
            let ids: std::collections::HashSet<_> = entries.iter().map(|e| e.id).collect();
            show(
                actions::flush_actions(account)?
                    .into_iter()
                    .filter(|e| ids.contains(&e.id))
                    .collect::<Vec<_>>(),
            )
        }
    }
}
