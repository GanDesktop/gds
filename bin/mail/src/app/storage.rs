use crate::features::{
    storage,
    transport::{Account, quota},
};
use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Show local database and file sizes across profiles, and available disk bytes.
    Usage,
    /// Check cached originals, their memberships and the full-text index.
    Check,
    /// Rebuild the disposable full-text index for every cached account.
    RepairIndex,
    /// Read the remote quota roots and resource limits for a folder.
    Quota {
        #[arg(long, default_value = "INBOX")]
        folder: String,
    },
}

pub(super) fn run(account: &Account, command: Command) -> Result<()> {
    let value = match command {
        Command::Usage => serde_json::to_value(storage::usage()?)?,
        Command::Check => serde_json::to_value(storage::check()?)?,
        Command::RepairIndex => serde_json::to_value(storage::repair()?)?,
        Command::Quota { folder } => serde_json::to_value(quota::read(account, &folder)?)?,
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
