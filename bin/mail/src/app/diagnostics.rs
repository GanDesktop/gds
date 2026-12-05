use crate::{
    entities::diagnostics::{Level, journal},
    features::transport::{Account, probe_connections},
};
use anyhow::Result;
use clap::Subcommand;
use std::io::Write;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Show or change the local connection logging level. Switching off clears the log.
    Level {
        #[arg(value_enum)]
        level: Option<Level>,
    },
    /// Print the same privacy-preserving report as the export preview in the window.
    Preview {
        /// Authenticate IMAP/SMTP and read INBOX quota before previewing.
        #[arg(long)]
        check: bool,
    },
    /// Clear retained connection events.
    Clear,
}
pub(super) fn run(command: Command, account: impl FnOnce() -> Result<Account>) -> Result<()> {
    match command {
        Command::Level { level } => {
            if let Some(level) = level {
                journal()?.set_level(level)?;
            }
            serde_json::to_writer(std::io::stdout().lock(), &journal()?.level()?)?;
            writeln!(std::io::stdout().lock())?;
        }
        Command::Preview { check } => {
            let checks = if check {
                probe_connections(&account()?)
            } else {
                Vec::new()
            };
            std::io::stdout()
                .lock()
                .write_all(journal()?.preview(&checks)?.as_bytes())?;
        }
        Command::Clear => journal()?.clear()?,
    }
    Ok(())
}
