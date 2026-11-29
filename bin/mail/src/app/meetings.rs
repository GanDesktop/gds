mod calendars;
use crate::{
    entities::message::Message,
    features::{
        calendar::rsvp::{self, Action},
        transport::{self, Account},
    },
};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand, ValueEnum};
#[derive(Args)]
pub(crate) struct Location {
    #[arg(long, default_value = "INBOX")]
    folder: String,
    #[arg(long)]
    epoch: u32,
    #[arg(long)]
    uid: u32,
    /// One-based event number among all calendar attachments.
    #[arg(long, default_value_t = 1)]
    event: usize,
}
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Response {
    Accept,
    Tentative,
    Decline,
    Cancel,
}
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Manage this account's synchronized CalDAV collections and individual occurrences.
    Calendars {
        #[command(subcommand)]
        command: calendars::Command,
    },
    /// Show local calendar events and their last delivery status for the selected account.
    List,
    /// Inspect a specific invitation in this account's IMAP folder.
    Show {
        #[command(flatten)]
        location: Location,
    },
    /// Update the local calendar and submit the invited attendee's explicit reply.
    Respond {
        #[command(flatten)]
        location: Location,
        #[arg(value_enum)]
        response: Response,
        #[arg(long, default_value = "Personal")]
        calendar: String,
        #[arg(long)]
        identity: Option<String>,
        /// Save the RSVP in the outbox without sending it.
        #[arg(long)]
        queue_only: bool,
    },
    /// Retry a queued or explicitly rejected RSVP using the same immutable message.
    Retry {
        #[command(flatten)]
        location: Location,
    },
}
fn load(a: &Account, l: Location, remote: bool) -> Result<rsvp::Prompt> {
    ensure!(l.event > 0, "Event numbers start at 1");
    let bytes = transport::body(a, &l.folder, l.epoch, l.uid, remote)?;
    let msg = Message::parse(&bytes)?;
    let (attachment, e) = msg
        .attachments
        .iter()
        .filter_map(|p| Some((p, p.invitation.as_ref()?.events().as_ref().ok()?)))
        .flat_map(|(p, events)| events.iter().map(move |e| (p, e)))
        .nth(l.event - 1)
        .context("No such invitation")?;
    let meeting = e
        .meeting
        .clone()
        .context("This event has no supported scheduling request")?;
    ensure!(
        meeting.matches_mime(attachment.calendar_method.as_deref()),
        "The MIME method conflicts with the invitation"
    );
    rsvp::prompt(a, meeting, msg.identity.address.as_deref())?
        .context("No invited sending identity belongs to this account")
}
pub(crate) fn run(a: &Account, command: Command, offline: bool) -> Result<()> {
    let json = match command {
        Command::Calendars { command } => calendars::run(a, command, offline)?,
        Command::List => serde_json::to_value(rsvp::agenda(a)?)?,
        Command::Show { location } => serde_json::to_value(load(a, location, !offline)?)?,
        Command::Respond {
            location,
            response,
            calendar,
            identity,
            queue_only,
        } => {
            let p = load(a, location, !offline)?;
            serde_json::to_value(p.choose(
                a,
                identity.as_deref(),
                &calendar,
                match response {
                    Response::Accept => Action::Accept,
                    Response::Tentative => Action::Tentative,
                    Response::Decline => Action::Decline,
                    Response::Cancel => Action::Cancel,
                },
                offline || queue_only,
            )?)?
        }
        Command::Retry { location } => {
            serde_json::to_value(load(a, location, !offline)?.retry(a, offline)?)?
        }
    };
    println!("{}", serde_json::to_string_pretty(&json)?);
    Ok(())
}
