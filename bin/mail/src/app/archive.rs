//! Operate on the same local folder store as the desktop.
use crate::features::{archive, transport::Account};
use anyhow::{Result, ensure};
use clap::Subcommand;
use std::{io, path::PathBuf};

#[derive(Subcommand)]
pub(crate) enum Command {
    Folders,
    Create {
        name: String,
    },
    List {
        folder: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Write the exact original EML to standard output.
    Read {
        id: String,
    },
    /// Accept EML files, mboxrd mailboxes, or directories containing them.
    Import {
        folder: String,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Export a directory of original EMLs, or a single mboxrd with --mbox.
    Export {
        folder: String,
        path: PathBuf,
        #[arg(long)]
        mbox: bool,
    },
    /// Preserve an IMAP message locally, then optionally move the server original to trash.
    Save {
        destination: String,
        #[arg(long, default_value = "INBOX")]
        folder: String,
        #[arg(long)]
        uid_validity: u32,
        #[arg(long)]
        uid: u32,
        #[arg(long)]
        cached: bool,
        #[arg(long)]
        trash: Option<String>,
    },
    Backup {
        path: PathBuf,
    },
    Restore {
        path: PathBuf,
    },
}
pub(crate) fn run(command: Command, account: impl FnOnce() -> Result<Account>) -> Result<()> {
    let mut db = archive::open()?;
    let result = match command {
        Command::Folders => serde_json::to_value(db.folders()?)?,
        Command::Create { name } => serde_json::json!({"id":db.create(&name)?}),
        Command::List {
            folder,
            offset,
            limit,
        } => serde_json::to_value(db.letters(&folder, offset, limit)?)?,
        Command::Read { id } => {
            io::copy(&mut db.raw(&id)?, &mut io::stdout().lock())?;
            return Ok(());
        }
        Command::Import { folder, paths } => {
            return report(archive::import(&mut db, &folder, &paths, &|| true)?);
        }
        Command::Export { folder, path, mbox } => {
            return report(archive::export(&db, &folder, &path, mbox, &|| true)?);
        }
        Command::Save {
            destination,
            folder,
            uid_validity,
            uid,
            cached,
            trash,
        } => {
            let result = crate::features::transport::archive_message(
                &account()?,
                &folder,
                uid_validity,
                uid,
                &destination,
                trash.as_deref(),
                !cached,
            )?;
            println!("{}", serde_json::to_string(&result)?);
            ensure!(
                result.remote_error.is_none()
                    && result.remote_action.as_ref().is_none_or(|e| matches!(
                        e.state,
                        crate::features::transport::actions::State::Applied
                            | crate::features::transport::actions::State::Pending
                    )),
                "Local copy saved. Check the server action in the JSON response"
            );
            return Ok(());
        }
        Command::Backup { path } => {
            db.backup(&path)?;
            return Ok(());
        }
        Command::Restore { path } => serde_json::json!({"restored":archive::restore(&path)?}),
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
fn report(r: archive::Report) -> Result<()> {
    println!("{}", serde_json::to_string(&r)?);
    ensure!(
        r.failures.is_empty(),
        "Some messages could not be transferred. See the JSON report."
    );
    Ok(())
}
