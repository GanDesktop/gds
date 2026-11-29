use crate::{
    entities::accounts::Security,
    features::transport::{
        Account,
        sieve::{self, Selection, Site},
    },
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde_json::{Value, json, to_value};
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Display the endpoint without contacting it.
    Endpoint,
    /// Save the server that may receive this account's IMAP sign-in.
    Configure {
        host: String,
        #[arg(long, default_value_t = 4190)]
        port: u16,
        #[arg(long,default_value="starttls",value_parser=["tls","starttls","plain-local"])]
        security: String,
    },
    /// Show capabilities, scripts, current source, rollback availability, and a concurrency token.
    List,
    Get {
        name: String,
    },
    /// Ask the server to validate this source without changing a server script.
    Check {
        file: PathBuf,
    },
    /// Write a fresh named revision and activate it if the previous active script still matches.
    Publish {
        file: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        expected: String,
    },
    /// Activate the selected existing script if both its digest and the active token match.
    Activate {
        name: String,
        #[arg(long)]
        digest: String,
        #[arg(long)]
        expected: String,
    },
    Rollback {
        #[arg(long)]
        expected: String,
    },
}
fn view(list: sieve::Listing) -> Result<Value> {
    let token = list.active.token()?;
    let mut value = to_value(list)?;
    value["token"] = json!(token);
    Ok(value)
}
fn read(path: &Path) -> Result<String> {
    ensure!(
        std::fs::metadata(path)?.len() <= 1024 * 1024,
        "Sieve editor limit is 1 MiB"
    );
    std::fs::read_to_string(path).context("Cannot read UTF-8 Sieve source")
}
pub(crate) fn run(account: &Account, command: Command) -> Result<()> {
    let site = sieve::site(account)?;
    let value = match command {
        Command::Endpoint => to_value(site)?,
        Command::Configure {
            host,
            port,
            security,
        } => to_value(sieve::configure(
            account,
            Site {
                host,
                port,
                security: match security.as_str() {
                    "tls" => Security::Tls,
                    "plain-local" => Security::PlainLocal,
                    _ => Security::Starttls,
                },
            },
        )?)?,
        Command::List => view(sieve::list(account, &site)?)?,
        Command::Get { name } => {
            let src = sieve::get(account, &site, &name)?;
            use sha2::Digest;
            json!({"name":name,"digest":format!("{:x}",sha2::Sha256::digest(src.as_bytes())),"text":src})
        }
        Command::Check { file } => {
            let warning = sieve::check(account, &site, &read(&file)?)?;
            json!({"valid":true,"warning":warning})
        }
        Command::Publish {
            file,
            name,
            expected,
        } => view(sieve::apply(
            account,
            &site,
            &expected,
            Selection::Revision(name),
            &read(&file)?,
        )?)?,
        Command::Activate {
            name,
            digest,
            expected,
        } => {
            let src = sieve::get(account, &site, &name)?;
            use sha2::Digest;
            ensure!(
                format!("{:x}", sha2::Sha256::digest(src.as_bytes())) == digest,
                "The selected server script changed"
            );
            view(sieve::apply(
                account,
                &site,
                &expected,
                Selection::Existing(name),
                &src,
            )?)?
        }
        Command::Rollback { expected } => view(sieve::rollback(account, &site, &expected)?)?,
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
