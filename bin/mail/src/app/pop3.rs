use crate::{
    entities::{
        accounts::{Endpoint, Security},
        pop3::Settings,
    },
    features::transport::pop3,
};
use anyhow::{Result, ensure};
use clap::{Subcommand, ValueEnum};
use std::io::{self, Read};
use uuid::Uuid;
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Encryption {
    Tls,
    Starttls,
    PlainLocal,
}
#[derive(Subcommand)]
pub(crate) enum Command {
    /// POP-only sources with their local destination folder IDs and policies.
    List,
    /// Read the POP3 password from standard input. By default keep server copies indefinitely.
    Add {
        #[arg(long)]
        name: String,
        #[arg(long)]
        host: String,
        #[arg(long)]
        user: String,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, value_enum, default_value = "tls")]
        security: Encryption,
        #[arg(long, default_value_t = 50)]
        window: u16,
        #[arg(long)]
        keep_days: Option<u16>,
    },
    /// Change the download window, retention or keyring password without contacting the mail server.
    Configure {
        id: Uuid,
        #[arg(long)]
        window: Option<u16>,
        #[arg(long, conflicts_with = "keep_forever")]
        keep_days: Option<u16>,
        #[arg(long)]
        keep_forever: bool,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Download the next window of unarchived messages; this command never issues DELE.
    Sync { id: Uuid },
    /// List the exact archived UIDLs eligible for remote deletion and return a one-use token.
    Preview { id: Uuid },
    /// Confirm only the UIDLs included in this source's last preview.
    Apply {
        id: Uuid,
        #[arg(long)]
        token: Uuid,
    },
    /// Forget the POP3 credentials and retention settings. The local mail folder remains.
    Remove {
        id: Uuid,
        #[arg(long)]
        confirm: bool,
    },
}
fn password() -> Result<String> {
    let mut password = String::new();
    io::stdin()
        .take(16 * 1024 + 1)
        .read_to_string(&mut password)?;
    ensure!(password.len() <= 16 * 1024, "Password input is too long");
    Ok(password.trim_end_matches(['\r', '\n']).to_owned())
}
pub(super) fn run(command: Command) -> Result<()> {
    let json = match command {
        Command::List => serde_json::to_value(pop3::list()?)?,
        Command::Add {
            name,
            host,
            user,
            port,
            security,
            window,
            keep_days,
        } => {
            let mode = match security {
                Encryption::Tls => Security::Tls,
                Encryption::Starttls => Security::Starttls,
                Encryption::PlainLocal => Security::PlainLocal,
            };
            let endpoint = Endpoint {
                host,
                user,
                security: mode,
                port: port.unwrap_or(if mode == Security::Tls { 995 } else { 110 }),
            };
            serde_json::to_value(pop3::save(
                None,
                Settings {
                    name,
                    endpoint,
                    window,
                    keep_days,
                },
                password()?,
            )?)?
        }
        Command::Configure {
            id,
            window,
            keep_days,
            keep_forever,
            password_stdin,
        } => {
            let old = pop3::source(id)?;
            let mut settings = old.settings.clone();
            if let Some(window) = window {
                settings.window = window;
            }
            if keep_forever || keep_days.is_some() {
                settings.keep_days = keep_days;
            }
            let replacement = if password_stdin {
                let p = password()?;
                ensure!(!p.is_empty(), "Enter the new POP3 password");
                p
            } else {
                String::new()
            };
            serde_json::to_value(pop3::save(Some(&old), settings, replacement)?)?
        }
        Command::Sync { id } => serde_json::to_value(pop3::sync(id)?)?,
        Command::Preview { id } => serde_json::to_value(pop3::preview(id)?)?,
        Command::Apply { id, token } => serde_json::json!({"deleted":pop3::apply(id,token)?}),
        Command::Remove { id, confirm } => {
            ensure!(confirm, "Confirm removal with --confirm");
            pop3::remove(id)?;
            serde_json::json!({"removed":id})
        }
    };
    println!("{}", serde_json::to_string(&json)?);
    Ok(())
}
