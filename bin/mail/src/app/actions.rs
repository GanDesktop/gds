use crate::features::transport::{
    Account,
    actions::{self, Action},
    folders,
    roles::{self, Role},
};
use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum, builder::PossibleValue};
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
    Archive,
    Junk,
    Inbox,
    Trash,
    Restore,
    Purge,
    EmptyTrash,
}

impl ValueEnum for Role {
    fn value_variants<'a>() -> &'a [Self] {
        &Self::ALL
    }
    fn to_possible_value(&self) -> Option<PossibleValue> {
        Some(PossibleValue::new(match self {
            Self::Archive => "archive",
            Self::Drafts => "drafts",
            Self::Sent => "sent",
            Self::Junk => "junk",
            Self::Trash => "trash",
        }))
    }
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Show configured and effective folders from the account's saved IMAP catalog.
    Roles,
    /// Route a role to a selectable folder or restore automatic SPECIAL-USE discovery.
    Map {
        #[arg(value_enum)]
        role: Role,
        #[arg(required_unless_present = "automatic", conflicts_with = "automatic")]
        folder: Option<String>,
        #[arg(long)]
        automatic: bool,
    },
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
    /// List tags, colors and the last advertised write capabilities for the selected messages.
    Labels {
        #[arg(long)]
        folder: String,
        #[arg(long)]
        epoch: u32,
        #[arg(long, value_delimiter = ',')]
        uid: Vec<u32>,
    },
    /// Apply or remove a tag. Colors belong to this device in all three scopes.
    Label {
        #[arg(long, value_enum)]
        scope: crate::entities::inbox::labels::Scope,
        #[arg(long)]
        name: String,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        folder: String,
        #[arg(long)]
        epoch: u32,
        #[arg(long, required = true, value_delimiter = ',')]
        uid: Vec<u32>,
        #[arg(long)]
        queue: bool,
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
fn show_edit(edit: actions::FolderEdit) -> Result<()> {
    edit.mappings?;
    show(edit.folders)
}

pub(crate) fn run(account: &Account, command: Command) -> Result<()> {
    match command {
        Command::Roles => {
            let mapped = roles::load(account)?;
            let catalog = folders(account, false)?;
            show(Role::ALL.map(|role| serde_json::json!({
                "role":role, "configured":mapped.get(&role), "effective":roles::resolve(&mapped,&catalog,role)
            })))
        }
        Command::Map { role, folder, .. } => show(roles::set(account, role, folder.as_deref())?),
        Command::Labels { folder, epoch, uid } => {
            show(actions::labels(account, &folder, epoch, &uid)?)
        }
        Command::Label {
            scope,
            name,
            color,
            remove,
            folder,
            epoch,
            uid,
            queue,
        } => {
            let action = crate::entities::inbox::labels::change(scope, &name, !remove)?;
            if let Some(color) = color {
                actions::label_color(account, scope, &name, &color)?;
            }
            let batch = actions::queue_actions(account, &folder, epoch, &uid, &action)?;
            if queue
                || batch
                    .iter()
                    .all(|e| matches!(e.state, actions::State::Applied | actions::State::Conflict))
            {
                show(batch)
            } else {
                let ids: std::collections::HashSet<_> = batch.iter().map(|e| e.id).collect();
                show(
                    actions::flush_actions(account)?
                        .into_iter()
                        .filter(|e| ids.contains(&e.id))
                        .collect::<Vec<_>>(),
                )
            }
        }
        Command::List => show(actions::action_list(account)?),
        Command::Flush => show(actions::flush_actions(account)?),
        Command::Acknowledge { id } => show(actions::acknowledge_action(account, id)?),
        Command::Retry { id } => show(actions::retry_action(account, id)?),
        Command::Create { name } => show_edit(actions::create_folder(account, &name)?),
        Command::Rename { old, new } => show_edit(actions::rename_folder(account, &old, &new)?),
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
            ensure!(
                to.is_none() || matches!(kind, Kind::Move | Kind::Copy | Kind::Trash),
                "--to is used with move, copy or trash"
            );
            let destination = |role: Role| -> Result<_> {
                let catalog = folders(account, false)?;
                let target = roles::resolve(&roles::load(account)?, &catalog, role)
                    .with_context(|| format!("No unique selectable destination for {}. Refresh folders and use actions map.", role.flag()))?;
                Ok((catalog, target))
            };
            let action = match kind {
                Kind::Read => Action::Seen(true),
                Kind::Unread => Action::Seen(false),
                Kind::Star => Action::Star(true),
                Kind::Unstar => Action::Star(false),
                Kind::Move => Action::Move(target()?),
                Kind::Copy => Action::Copy(target()?),
                Kind::Archive => {
                    let (catalog, folder) = destination(Role::Archive)?;
                    roles::archive_action(&catalog, folder)
                }
                Kind::Junk => Action::Move(destination(Role::Junk)?.1),
                Kind::Inbox => Action::Move("INBOX".into()),
                Kind::Trash => Action::Trash(match to {
                    Some(folder) => folder,
                    None => destination(Role::Trash)?.1,
                }),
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
            let entries = if matches!(kind, Kind::Junk) {
                crate::features::transport::junk::train(
                    account,
                    &folder,
                    epoch,
                    &uid,
                    crate::features::transport::junk::Verdict::Junk,
                )?
            } else {
                actions::queue_actions(account, &folder, epoch, &uid, &action)?
            };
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
