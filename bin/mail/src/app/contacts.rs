mod dav;
use crate::{
    entities::contacts::{Kind, email_key, group_key},
    features::{contacts, transport::Account},
};
use anyhow::{Result, ensure};
use clap::Subcommand;
use uuid::Uuid;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Manage a remote CardDAV address book or its offline contacts.
    #[command(subcommand)]
    Carddav(dav::Action),
    List,
    /// Without an id a new contact is created. Supply all of its email addresses.
    Person {
        #[arg(long, requires = "revision")]
        id: Option<Uuid>,
        #[arg(long, requires = "id")]
        revision: Option<i64>,
        #[arg(long)]
        name: String,
        #[arg(long, required = true)]
        email: Vec<String>,
    },
    Group {
        #[arg(long, requires = "revision")]
        id: Option<Uuid>,
        #[arg(long, requires = "id")]
        revision: Option<i64>,
        #[arg(long)]
        name: String,
        #[arg(long)]
        member: Vec<Uuid>,
    },
    DeletePerson {
        id: Uuid,
        #[arg(long)]
        revision: i64,
    },
    DeleteGroup {
        id: Uuid,
        #[arg(long)]
        revision: i64,
    },
    Recent,
    Suggest {
        query: String,
    },
    /// Suppress this mailbox or group's suggestions for the selected account.
    Hide {
        #[arg(long, conflicts_with = "group", required_unless_present = "group")]
        email: Option<String>,
        #[arg(long)]
        group: Option<Uuid>,
    },
    Unhide {
        key: String,
    },
}
pub(super) fn run(account: &Account, command: Command) -> Result<()> {
    let mut db = contacts::book()?;
    let value = match command {
        Command::Carddav(action) => return dav::run(account, action),
        Command::List => serde_json::to_value(db.catalogue()?)?,
        Command::Person {
            id,
            revision,
            name,
            email,
        } => {
            let id = id.map(|v| v.to_string());
            let id = db.save_person(id.as_deref().zip(revision), &name, &email)?;
            serde_json::json!({"id":id})
        }
        Command::Group {
            id,
            revision,
            name,
            member,
        } => {
            let id = id.map(|v| v.to_string());
            let members = member.iter().map(Uuid::to_string).collect::<Vec<_>>();
            serde_json::json!({"id":db.save_group(id.as_deref().zip(revision),&name,&members)?})
        }
        Command::DeletePerson { id, revision } => {
            return db.remove(Kind::Person, &id.to_string(), revision);
        }
        Command::DeleteGroup { id, revision } => {
            return db.remove(Kind::Group, &id.to_string(), revision);
        }
        Command::Recent => {
            let dir = contacts::load(account)?;
            serde_json::json!({"recent":dir.recent.iter().filter(|e|!dir.hidden.contains(&email_key(e))).collect::<Vec<_>>(),"hidden":dir.hidden})
        }
        Command::Suggest { query } => {
            serde_json::to_value(contacts::load(account)?.suggest(&query, 20))?
        }
        Command::Hide { email, group } => {
            let key = if let Some(group) = group {
                group_key(&group.to_string())
            } else {
                email_key(&crate::entities::identity::mailbox(
                    email.as_deref().unwrap_or_default(),
                )?)
            };
            return db.hide(&contacts::scope(account), &key);
        }
        Command::Unhide { key } => {
            ensure!(
                key.starts_with("email:") || key.starts_with("group:"),
                "Unknown suggestion key"
            );
            return db.unhide(&contacts::scope(account), &key);
        }
    };
    println!("{}", serde_json::to_string(&value)?);
    Ok(())
}
