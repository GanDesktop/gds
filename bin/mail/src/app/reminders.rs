use crate::{
    features::{
        reminders::{self, Kind, Location},
        transport::Account,
    },
    shared::wall_time::Moment,
};
use anyhow::Result;
use clap::Subcommand;
use serde_json::json;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Set or reschedule a reminder. Use an offset to disambiguate local clock changes.
    Set {
        kind: Kind,
        #[arg(long, default_value = "INBOX")]
        folder: String,
        #[arg(long)]
        epoch: u32,
        #[arg(long)]
        uid: u32,
        #[arg(long)]
        at: String,
        /// Only reschedule if the cached reminder still has this exact revision.
        #[arg(long)]
        if_revision: Option<String>,
    },
    /// List upcoming and already due reminders with their exact source locations.
    List,
    /// Finish or cancel the specific revision returned by list or set.
    Dismiss { revision: String },
    /// Claim this account's due reminders once (the desktop does this automatically).
    Due,
}
pub(super) fn run(account: &Account, cmd: Command) -> Result<()> {
    let key = account.incoming_key()?;
    let result = match cmd {
        Command::Set {
            kind,
            folder,
            epoch,
            uid,
            at,
            if_revision,
        } => {
            json!({"revision":reminders::set(&key,&Location{folder,epoch,uid},kind,Moment::from_cli(&at)?.due,if_revision.as_deref())?})
        }
        Command::List => json!(reminders::list(&key)?),
        Command::Dismiss { revision } => {
            reminders::dismiss(&key, &revision)?;
            json!({"dismissed":true})
        }
        Command::Due => json!(reminders::due(&key)?),
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
