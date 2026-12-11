use crate::features::backup;
use anyhow::{Result, ensure};
use clap::Subcommand;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Save the local mail profile in a new backup file.
    Create { path: PathBuf },
    /// Verify every store checksum and display the manifest.
    Inspect { path: PathBuf },
    /// Stage a verified profile for the next launch. The previous profile is kept separately.
    Restore {
        path: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Show the previous-profile location for a restore waiting for restart.
    Status,
    /// Withdraw a staged restore and continue using the current profile.
    Cancel,
    /// Activate a prepared restore after closing other GDS Mail processes.
    Activate,
}
pub(super) fn run(command: Command) -> Result<()> {
    let value = match command {
        Command::Create { path } => serde_json::to_value(backup::create(&path)?)?,
        Command::Inspect { path } => serde_json::to_value(backup::inspect(&path)?)?,
        Command::Restore { path, confirm } => {
            ensure!(
                confirm,
                "Review the backup using backup inspect, then pass --confirm"
            );
            serde_json::to_value(backup::prepare_verified(&path, None)?)?
        }
        Command::Status => serde_json::json!({"previous_profile": backup::pending()?}),
        Command::Cancel => {
            backup::cancel()?;
            serde_json::json!({"cancelled":true})
        }
        Command::Activate => serde_json::json!({"pending":backup::pending()?}),
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
