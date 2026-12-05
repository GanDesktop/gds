//! CLI uses the same directory synchronization and guarded writes as the address-book window.
use crate::{
    entities::contacts::dav::{Change, Fields},
    features::{
        contacts::{self, carddav},
        transport::Account,
    },
};
use anyhow::{Result, ensure};
use clap::Subcommand;
use std::io::Read;

#[derive(Subcommand)]
pub(in crate::app) enum Action {
    /// Show this account's remote directories.
    List,
    /// Connect a CardDAV collection. Pipe a password on stdin if a login is supplied.
    Add {
        #[arg(long)]
        name: String,
        #[arg(long)]
        url: String,
        #[arg(long, default_value = "")]
        login: String,
    },
    Cards {
        book: String,
    },
    Sync {
        book: String,
    },
    Reconnect {
        book: String,
    },
    Forget {
        book: String,
    },
    Create {
        book: String,
        #[arg(long)]
        name: String,
        #[arg(long, required = true)]
        email: Vec<String>,
    },
    Edit {
        book: String,
        href: String,
        #[arg(long)]
        revision: i64,
        #[arg(long)]
        name: String,
        #[arg(long, required = true)]
        email: Vec<String>,
    },
    Delete {
        book: String,
        href: String,
        #[arg(long)]
        revision: i64,
    },
    Resolve {
        book: String,
        href: String,
        #[arg(long)]
        revision: i64,
        #[arg(long, value_enum)]
        keep: Side,
    },
}
#[derive(Clone, clap::ValueEnum)]
pub(in crate::app) enum Side {
    Local,
    Server,
}
fn password() -> Result<String> {
    let mut value = String::new();
    std::io::stdin().take(8193).read_to_string(&mut value)?;
    ensure!(value.len() <= 8192, "Password exceeds input limit");
    Ok(value.trim_end_matches(['\r', '\n']).into())
}
pub(super) fn run(account: &Account, action: Action) -> Result<()> {
    let owner = contacts::scope(account);
    let network = |cmd: &mut std::process::Command| account.configure_network(cmd);
    let db = contacts::book()?;
    let result = match action {
        Action::List => serde_json::to_value(db.dav_sources(&owner)?)?,
        Action::Add { name, url, login } => {
            let pw = if login.is_empty() {
                String::new()
            } else {
                password()?
            };
            serde_json::json!({"id":carddav::add(&owner,&name,&url,&login,&pw,&network)?})
        }
        Action::Cards { book } => {
            ensure!(
                db.dav_sources(&owner)?.iter().any(|s| s.id == book),
                "Directory unavailable for this account"
            );
            serde_json::to_value(db.dav_cards(&book)?)?
        }
        Action::Sync { book } => return carddav::synchronize(&owner, &book, &network),
        Action::Reconnect { book } => {
            return carddav::reconnect(&owner, &book, &password()?, &network);
        }
        Action::Forget { book } => return carddav::forget(&owner, &book),
        Action::Create { book, name, email } => {
            let href = carddav::edit(
                &owner,
                &book,
                carddav::Edit::Create(Fields::checked(&name, &email)?),
            )?;
            serde_json::json!({"href":href})
        }
        Action::Edit {
            book,
            href,
            revision,
            name,
            email,
        } => {
            carddav::edit(
                &owner,
                &book,
                carddav::Edit::Change(
                    &href,
                    revision,
                    Change::Save(Fields::checked(&name, &email)?),
                ),
            )?;
            return Ok(());
        }
        Action::Delete {
            book,
            href,
            revision,
        } => {
            carddav::edit(
                &owner,
                &book,
                carddav::Edit::Change(&href, revision, Change::Delete),
            )?;
            return Ok(());
        }
        Action::Resolve {
            book,
            href,
            revision,
            keep,
        } => {
            carddav::edit(
                &owner,
                &book,
                carddav::Edit::Resolve(&href, revision, matches!(keep, Side::Local)),
            )?;
            return Ok(());
        }
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
