use crate::features::transport::{
    Account, actions,
    junk::{self, Verdict},
};
use anyhow::Result;
use clap::Subcommand;
use serde_json::to_value;
#[derive(Subcommand)]
pub(crate) enum Command {
    Status,
    Enable,
    Disable,
    /// Give an exact From mailbox priority over learned classifications.
    Allow {
        address: String,
    },
    Unallow {
        address: String,
    },
    /// Correct or train selected messages. Good moves a quarantined letter back to its known origin.
    Train {
        verdict: Verdict,
        #[arg(long, default_value = "INBOX")]
        folder: String,
        #[arg(long)]
        epoch: u32,
        #[arg(long, required = true)]
        uid: Vec<u32>,
        #[arg(long)]
        queue: bool,
    },
    /// Recover a retained original into a local-only folder, even after server deletion.
    Recover {
        id: i64,
        #[arg(long, default_value = "Recovered mail")]
        folder: String,
    },
}
pub(crate) fn run(account: &Account, command: Command) -> Result<()> {
    let output = match command {
        Command::Status => to_value(junk::status(account)?)?,
        Command::Enable | Command::Disable => {
            to_value(junk::enable(account, matches!(command, Command::Enable))?)?
        }
        Command::Allow { address } => to_value(junk::trust(account, &address, true)?)?,
        Command::Unallow { address } => to_value(junk::trust(account, &address, false)?)?,
        Command::Recover { id, folder } => to_value(junk::recover(account, id, &folder)?)?,
        Command::Train {
            verdict,
            folder,
            epoch,
            uid,
            queue,
        } => {
            let pending = junk::train(account, &folder, epoch, &uid, verdict)?;
            if queue || pending.is_empty() {
                to_value(pending)?
            } else {
                let ids: std::collections::HashSet<_> = pending.into_iter().map(|e| e.id).collect();
                to_value(
                    actions::flush_actions(account)?
                        .into_iter()
                        .filter(|e| ids.contains(&e.id))
                        .collect::<Vec<_>>(),
                )?
            }
        }
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
