//! Configure a file service, manage durable draft references and review or revoke outgoing links.
use crate::{
    features::{
        draft::{Entry, Fields, Store},
        transport::{Account, cloud},
    },
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use std::{
    io::{self, IsTerminal, Read},
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Check the HTTPS endpoint, then save a separate Nextcloud app password from stdin.
    Authorize {
        base: String,
        login: String,
    },
    Sites,
    List,
    /// Select a file for this draft, recording its current identity and requested read-only scope.
    Add {
        #[arg(long)]
        draft: Uuid,
        #[arg(long)]
        site: Uuid,
        #[arg(long)]
        expires: String,
        #[arg(long)]
        protected: bool,
        path: PathBuf,
    },
    /// Upload or retry. For a password-protected share, pipe its separate reader password to stdin.
    Upload {
        id: Uuid,
    },
    /// Check the live sharing scope, remote file identity, and expiration.
    Verify {
        id: Uuid,
    },
    /// Disable this share on Nextcloud. The private file remains in the user's cloud storage.
    Revoke {
        id: Uuid,
    },
    /// Remove this reference from its draft. Use revoke to disable a previously shared link.
    Detach {
        #[arg(long)]
        draft: Uuid,
        id: Uuid,
    },
}
fn input() -> Result<String> {
    ensure!(
        !io::stdin().is_terminal(),
        "Pipe the password through standard input"
    );
    let mut value = String::new();
    io::stdin().take(8193).read_to_string(&mut value)?;
    ensure!(value.len() <= 8192, "Password exceeds the supported length");
    Ok(value.trim_end_matches(['\r', '\n']).to_string())
}
fn edit(account: &Account, id: Uuid, op: impl FnOnce(&mut Fields) -> Result<()>) -> Result<()> {
    let (store, entries) = Store::open(
        &data_dir()?,
        account.incoming_key().ok().as_deref(),
        Some(&account.sender_key()?),
    )?;
    let mut draft = entries
        .into_iter()
        .find(|e| e.id == id)
        .context("No such local draft")?;
    op(&mut draft.fields)?;
    store.save(&Entry {
        revision: draft.revision + 1,
        ..draft
    })?;
    Ok(())
}
pub(crate) fn run(a: &Account, cmd: Command) -> Result<()> {
    let result = match cmd {
        Command::Authorize { base, login } => {
            serde_json::to_value(cloud::authorize(a, &base, &login, &input()?)?)?
        }
        Command::Sites => serde_json::to_value(cloud::sites(a)?)?,
        Command::List => serde_json::to_value(cloud::assets(a)?)?,
        Command::Add {
            draft,
            site,
            expires,
            protected,
            path,
        } => {
            let mut result = None;
            edit(a, draft, |f| {
                let added = cloud::add(a, draft, site, &path, &expires, protected)?;
                f.clouds.push(added.clone());
                result = Some(added);
                Ok(())
            })?;
            serde_json::to_value(result)?
        }
        Command::Upload { id } => {
            let protected = cloud::assets(a)?
                .into_iter()
                .find(|v| v.reference.id == id)
                .context("No such cloud attachment")?
                .protected;
            let pw = if protected { input()? } else { String::new() };
            serde_json::to_value(cloud::upload(
                a,
                id,
                &pw,
                &cloud::Control::default(),
                |n| eprintln!("{n}"),
            )?)?
        }
        Command::Verify { id } => {
            let asset = cloud::assets(a)?
                .into_iter()
                .find(|v| v.reference.id == id)
                .context("No such cloud attachment")?;
            let seals = cloud::seal(a, asset.draft, &[asset.reference])?;
            let _guard = cloud::verify(a, &seals)?;
            serde_json::to_value(seals)?
        }
        Command::Revoke { id } => {
            cloud::revoke(a, id)?;
            serde_json::json!({"revoked":id})
        }
        Command::Detach { draft, id } => {
            edit(a, draft, |f| {
                f.clouds.retain(|r| r.id != id);
                Ok(())
            })?;
            serde_json::json!({"detached":id})
        }
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
