use crate::{
    entities::identity::Identity,
    features::{identities::book, transport::Account},
};
use anyhow::{Context, Result};
use clap::Subcommand;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Subcommand)]
pub(super) enum Command {
    List,
    /// Create an alias, or edit an existing identity using its id. The all-zero UUID is the primary identity.
    Set {
        #[arg(long)]
        id: Option<Uuid>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        reply_to: Option<String>,
        #[arg(long)]
        envelope: Option<String>,
        /// Read the UTF-8 signature. An empty file clears it.
        #[arg(long)]
        signature_file: Option<PathBuf>,
    },
    Remove {
        id: Uuid,
    },
}

pub(super) fn run(account: &Account, command: Command) -> Result<()> {
    let mut db = book(account)?;
    let items = db.list()?;
    let find = |id| {
        items
            .iter()
            .find(|i| i.id == id)
            .cloned()
            .context("Unknown sender identity")
    };
    match command {
        Command::List => println!("{}", serde_json::to_string_pretty(&items)?),
        Command::Set {
            id,
            from,
            reply_to,
            envelope,
            signature_file,
        } => {
            let mut item = match id {
                Some(id) => find(id)?,
                None => Identity {
                    id: Uuid::new_v4(),
                    ..Identity::primary(String::new())
                },
            };
            if let Some(v) = from {
                item.from = v;
            }
            if let Some(v) = reply_to {
                item.reply_to = v;
            }
            if let Some(v) = envelope {
                item.envelope = v;
            }
            if let Some(path) = signature_file {
                item.signature = std::fs::read_to_string(path)?;
            }
            println!("{}", serde_json::to_string_pretty(&db.save(item)?)?);
        }
        Command::Remove { id } => db.remove(&find(id)?)?,
    }
    Ok(())
}
