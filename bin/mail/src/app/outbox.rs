use crate::{
    entities::outbox::Item,
    features::transport::{self, Account},
};
use anyhow::{Result, bail};
use clap::Subcommand;
use uuid::Uuid;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Show outgoing snapshots for this account.
    List,
    /// Show per-recipient outcomes and the delivery and archive attempt history.
    Show { id: Uuid },
    /// Count this message in the IMAP inbox and sent mailbox without marking it read.
    Observe { id: Uuid },
    /// Read the matched remote RFC Message-IDs from this item’s IMAP Sent folder.
    ObserveSent { id: Uuid },
    /// Process safely queued messages and pending sent copies.
    Flush,
    /// Confirm that this restored snapshot's recipient outcomes and Sent mailbox were reviewed.
    ReviewRestored {
        id: Uuid,
        #[arg(long)]
        confirm: bool,
    },
    /// Try a queued message once.
    Submit { id: Uuid },
    /// Submit this existing Google outbox item using the Gmail HTTPS API.
    SubmitGmail { id: Uuid },
    /// Explicitly release a scheduled or grace-period message before its deadline.
    SendNow { id: Uuid },
    /// Cancel a held snapshot before submission. Its original draft remains available.
    Cancel { id: Uuid },
    /// Retry only addresses with a known negative result.
    Retry { id: Uuid },
    /// Recheck the sent mailbox and append only if the saved policy allows it.
    Archive { id: Uuid },
    /// Look for the exact Message-ID after a missing final acknowledgement.
    Check { id: Uuid },
}
pub(super) fn run(account: &Account, command: Command) -> Result<()> {
    let value = match command {
        Command::List => serde_json::to_value(transport::outbox_items(account)?)?,
        Command::ObserveSent { id } => serde_json::to_value(transport::observe_sent(account, id)?)?,
        Command::Observe { id } => serde_json::to_value(transport::observe_outbox(account, id)?)?,
        Command::Show { id } => {
            let items = transport::outbox_items(account)?;
            let item = items
                .into_iter()
                .find(|r| r.id == id)
                .ok_or_else(|| anyhow::anyhow!("No outgoing message with that ID"))?;
            serde_json::json!({"message":item,"attempts":transport::outbox_attempts(account,id)?})
        }
        Command::ReviewRestored { id, confirm } => {
            anyhow::ensure!(
                confirm,
                "Inspect the item, recipients, attempts and sent mailbox, then pass --confirm"
            );
            serde_json::to_value(transport::review_restored(account, id)?)?
        }
        Command::Flush => serde_json::to_value(transport::flush_outbox(account)?)?,
        Command::Submit { id } => serde_json::to_value(transport::submit_queued(account, id)?)?,
        Command::SubmitGmail { id } => {
            serde_json::to_value(transport::submit_via_gmail(account, id)?)?
        }
        Command::SendNow { id } => {
            serde_json::to_value(transport::send_scheduled_now(account, id)?)?
        }
        Command::Cancel { id } => serde_json::to_value(transport::cancel_scheduled(account, id)?)?,
        Command::Retry { id } => serde_json::to_value(transport::retry_delivery(account, id)?)?,
        Command::Archive { id } => serde_json::to_value(transport::retry_archive(account, id)?)?,
        Command::Check { id } => serde_json::to_value(transport::reconcile_delivery(account, id)?)?,
    };
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}
pub(super) fn submitted(item: &Item) -> Result<()> {
    println!("{}", serde_json::to_string(item)?);
    if item.delivery != "accepted" {
        let recipients = item
            .recipients
            .iter()
            .filter(|r| r.state != "accepted")
            .map(|r| format!("{} ({})", r.address, r.state))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "Outbox {}: {}. {} {}",
            item.id,
            item.delivery,
            item.detail,
            recipients
        );
    }
    Ok(())
}
