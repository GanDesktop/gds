use crate::{
    entities::inbox::download::Policy,
    features::transport::{Account, download},
};
use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Show effective settings and current usage. Omit --folder for the whole account.
    Show {
        #[arg(long, default_value = "")]
        folder: String,
    },
    /// Replace the rule. Omit a budget for unlimited bytes, or days for the latest page.
    Set {
        #[arg(long, default_value = "")]
        folder: String,
        /// Prefetch this many calendar days; zero covers all dates.
        #[arg(long)]
        days: Option<u16>,
        #[arg(long)]
        headers_only: bool,
        #[arg(long)]
        body_bytes: Option<i64>,
        #[arg(long)]
        attachment_bytes: Option<i64>,
        /// Make all downloadable mail in this folder available offline.
        #[arg(long)]
        pin: bool,
    },
    /// Remove the override. An omitted folder resets account defaults.
    Inherit {
        #[arg(long, default_value = "")]
        folder: String,
    },
    /// Download according to the effective rule and enforce budgets.
    Sync {
        #[arg(long, default_value = "INBOX")]
        folder: String,
    },
    /// Apply all current budgets, after checking each candidate on the server.
    Clean,
}

pub(super) fn run(account: &Account, command: Command) -> Result<()> {
    let result = match command {
        Command::Show { folder } => serde_json::to_value(download::status(account, &folder)?)?,
        Command::Set {
            folder,
            days,
            headers_only,
            body_bytes,
            attachment_bytes,
            pin,
        } => {
            download::set(
                account,
                &folder,
                Some(&Policy {
                    days,
                    prefetch: !headers_only,
                    body_budget: body_bytes,
                    attachment_budget: attachment_bytes,
                    pin,
                }),
            )?;
            serde_json::to_value(download::status(account, &folder)?)?
        }
        Command::Inherit { folder } => {
            download::set(account, &folder, None)?;
            serde_json::to_value(download::status(account, &folder)?)?
        }
        Command::Sync { folder } => serde_json::to_value(download::synchronize(account, &folder)?)?,
        Command::Clean => serde_json::to_value(download::clean(account)?)?,
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

#[cfg(test)]
mod tests;
