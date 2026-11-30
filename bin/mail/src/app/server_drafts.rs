use crate::{
    entities::attachment::Attachment,
    features::{
        draft::{Entry, Fields, Store, replica::Resolution},
        transport::{self, Account},
    },
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Keep {
    Local,
    Server,
    Both,
}
#[derive(Subcommand)]
pub(crate) enum Command {
    /// List local drafts and unresolved server versions without connecting.
    List,
    /// Show the editable fields, attachment names and compared versions.
    Show { id: Uuid },
    /// Save new or changed fields locally. Existing unspecified fields are retained.
    Save {
        #[arg(long)]
        id: Option<Uuid>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        body_file: Option<PathBuf>,
        #[arg(long = "attach")]
        files: Vec<PathBuf>,
    },
    /// Reconcile local drafts, acknowledged sends and discarded versions over IMAP.
    Sync,
    /// Keep reviewed contents locally and journal the decision for the next sync.
    Resolve {
        id: Uuid,
        #[arg(value_enum)]
        keep: Keep,
        #[arg(long, default_value_t = 1)]
        version: usize,
        #[arg(long)]
        if_match: Option<String>,
    },
    /// Discard this local draft. A changed server version will require comparison.
    Discard {
        id: Uuid,
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// Send the saved immutable draft through the account's outbox.
    Send { id: Uuid },
}

pub(crate) fn run(account: &Account, cmd: Command) -> Result<()> {
    let incoming = account
        .has_incoming()
        .then(|| account.incoming_key())
        .transpose()?;
    let sender = account
        .has_outgoing()
        .then(|| account.sender_key())
        .transpose()?;
    let (db, entries) = Store::open(&data_dir()?, incoming.as_deref(), sender.as_deref())?;
    let by_id = |id| {
        entries
            .iter()
            .find(|e| e.id == id)
            .cloned()
            .context("Unknown local draft")
    };
    let sync = || {
        for source in transport::draft_replica::accepted_sources(account)? {
            db.acknowledge_source(&source)?;
        }
        db.server_sync(None, |r| transport::draft_replica::synchronize(account, r))
    };
    let json = match cmd {
        Command::Sync => serde_json::to_value(sync()?)?,
        Command::List => {
            let (_, conflicts) = db.server_entries()?;
            serde_json::json!({"drafts":entries.iter().map(|e|serde_json::json!({"id":e.id,"subject":e.fields.subject})).collect::<Vec<_>>(),
                "conflicts":conflicts.iter().map(|c|c.id).collect::<Vec<_>>()})
        }
        Command::Show { id } => {
            let (_, conflicts) = db.server_entries()?;
            let local = entries.iter().find(|e| e.id == id).map(|e| &e.fields);
            let conflict = conflicts.iter().find(|c| c.id == id);
            ensure!(local.is_some() || conflict.is_some(), "Unknown draft");
            let tag = conflict
                .map(|c| Store::comparison_tag(id, local, c))
                .transpose()?;
            serde_json::json!({"id":id,"comparison_tag":tag,"local":local,"conflict":conflict.is_some(),"server":conflict.into_iter().flat_map(|c|&c.variants)
                .map(|v|serde_json::json!({"head":v.head,"fields":v.bundle.fields})).collect::<Vec<_>>()})
        }
        Command::Save {
            id,
            to,
            subject,
            body_file,
            files,
        } => {
            let mut entry = match id {
                Some(id) => by_id(id)?,
                None => Entry {
                    id: Uuid::new_v4(),
                    revision: 0,
                    fields: Fields::default(),
                },
            };
            if let Some(to) = to {
                entry.fields.to = to;
            }
            if let Some(subject) = subject {
                entry.fields.subject = subject;
            }
            if let Some(path) = body_file {
                let body = std::fs::read_to_string(path)?;
                entry.fields.format.changed(&entry.fields.body, &body);
                entry
                    .fields
                    .attachments
                    .retain(|a| a.inline.is_none_or(|id| entry.fields.format.uses(id)));
                entry.fields.body = body;
            }
            for path in files {
                entry
                    .fields
                    .attachments
                    .push(Attachment::snapshot(&path, |_, _| {})?);
            }
            entry.revision += 1;
            db.save(&entry)?;
            serde_json::json!({"id":entry.id})
        }
        Command::Resolve {
            id,
            keep,
            version,
            if_match,
        } => {
            db.resolve_server(
                id,
                match keep {
                    Keep::Local => Resolution::Local,
                    Keep::Both => Resolution::Both,
                    Keep::Server => Resolution::Server(
                        version
                            .checked_sub(1)
                            .context("Version numbers begin at one")?,
                    ),
                },
                if_match.as_deref(),
            )?;
            serde_json::json!({"id":id,"pending_sync":true})
        }
        Command::Discard { id, confirm } => {
            ensure!(confirm, "Confirm discarding this draft");
            let mut e = by_id(id)?;
            e.revision += 1;
            e.fields = Fields::default();
            db.save(&e)?;
            serde_json::json!({"id":id,"pending_sync":true})
        }
        Command::Send { id } => {
            let entry = by_id(id)?;
            let (plain, html) = entry.fields.alternatives();
            let attachments = db.attachments(&entry)?;
            let source = Store::source(id, &entry.fields)?;
            let clouds = transport::cloud::seal(account, id, &entry.fields.clouds)?;
            let sender = entry.fields.delivery_identity(
                &crate::features::identities::book(account)?.list()?,
                account.sender_address().as_deref(),
            )?;
            let f = entry.fields;
            let msg = transport::Outgoing {
                protection: f.protection,
                plain,
                html,
                attachments,
                to: f.to,
                cc: f.cc,
                bcc: f.bcc,
                subject: f.subject,
                thread: f.thread,
                identity: sender,
            };
            let queued = transport::queue_clouds_with_choice(
                account,
                &msg,
                Some(&source),
                crate::entities::outbox::schedule::Choice::Now,
                clouds,
            )?;
            let item = transport::submit_queued(account, queued.id)?;
            if item.delivery == "accepted" {
                db.sent(id, entry.revision)?;
            }
            serde_json::to_value(item)?
        }
    };
    println!("{}", serde_json::to_string(&json)?);
    Ok(())
}
