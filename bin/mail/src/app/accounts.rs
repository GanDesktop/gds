//! Account metadata is safe to display as JSON. Passwords are supplied only by a
//! pipe, keeping them out of saved settings, process arguments and terminal echo.
use std::{
    fs::File,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    entities::accounts::{Security, Settings},
    features::{accounts, transport::Protocol},
};

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Probe {
    Imap,
    Smtp,
    Both,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Service {
    Imap,
    Smtp,
}

#[derive(Subcommand)]
pub(crate) enum Action {
    /// List profiles and the selected profile, without reading the keyring.
    List,
    /// Find provider-hosted HTTPS configuration or mail DNS SRV records without signing in.
    Discover { address: String },
    /// Verify and display a server's certificate without reading or sending login credentials.
    Certificate {
        #[arg(value_enum)]
        protocol: Service,
        host: String,
        port: u16,
        /// Require STARTTLS before inspecting the certificate. Default: implicit TLS.
        #[arg(long)]
        starttls: bool,
    },
    /// Add a profile. Pipe a JSON object with imap and smtp passwords to stdin.
    Add {
        #[arg(long, value_name = "SETTINGS.json")]
        settings: PathBuf,
    },
    /// Edit non-secret settings or rotate either password.
    Edit {
        id: Uuid,
        #[arg(long, value_name = "SETTINGS.json")]
        settings: Option<PathBuf>,
        /// Read replacement passwords from a JSON object on stdin. Omit a field to keep it.
        #[arg(long)]
        passwords_stdin: bool,
    },
    /// Make this enabled profile the default.
    Select { id: Uuid },
    /// Allow connections for this profile.
    Enable { id: Uuid },
    /// Pause connections. Keep cached mail and credentials.
    Disable { id: Uuid },
    /// Authenticate to a saved endpoint without sending or fetching any mail.
    Test {
        id: Uuid,
        #[arg(value_enum, default_value = "both")]
        protocol: Probe,
    },
    /// Remove the profile and keyring credentials. Local drafts, outbox and server mail are retained.
    Remove {
        id: Uuid,
        /// Also delete this profile's downloaded messages, headers and search entries.
        #[arg(long)]
        clear_received_cache: bool,
    },
    /// Finish deferred credential deletion or clear received data for a removed profile.
    Cleanup {
        #[arg(long, value_name = "REMOVED_PROFILE_ID")]
        clear_received_cache: Option<Uuid>,
    },
}

fn display(value: impl Serialize) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer_pretty(&mut output, &value)?;
    writeln!(output)?;
    Ok(())
}

fn read_settings(path: PathBuf) -> Result<Settings> {
    let config = File::open(&path).with_context(|| format!("Open {}", path.display()))?;
    serde_json::from_reader(config).context("Invalid account settings JSON")
}

fn supplied_passwords() -> Result<accounts::Passwords> {
    let stdin = io::stdin();
    ensure!(
        !stdin.is_terminal(),
        "Pipe the IMAP and SMTP password JSON to stdin, or use Account settings in the app"
    );
    serde_json::from_reader(stdin.lock())
        .context("Expected a password JSON object with imap or smtp fields")
}

pub(crate) fn run(action: Action) -> Result<()> {
    let store = accounts::registry()?;
    match action {
        Action::Discover { address } => display(accounts::discovery::discover(&address)?),
        Action::Certificate {
            protocol,
            host,
            port,
            starttls,
        } => display(accounts::discovery::inspect(
            match protocol {
                Service::Imap => Protocol::Imap,
                Service::Smtp => Protocol::Smtp,
            },
            &host,
            port,
            if starttls {
                Security::Starttls
            } else {
                Security::Tls
            },
        )?),
        Action::List => {
            display(serde_json::json!({"active":store.active()?, "accounts":store.list()?}))
        }
        Action::Add { settings } => display(accounts::save(
            None,
            read_settings(settings)?,
            supplied_passwords()?,
        )?),
        Action::Edit {
            id,
            settings,
            passwords_stdin,
        } => {
            ensure!(
                settings.is_some() || passwords_stdin,
                "Supply changed settings or replacement passwords"
            );
            let prior = store.get(id)?;
            let settings = settings
                .map(read_settings)
                .transpose()?
                .unwrap_or_else(|| prior.settings.clone());
            let replacement = if passwords_stdin {
                supplied_passwords()?
            } else {
                accounts::Passwords::default()
            };
            display(accounts::save(Some(&prior), settings, replacement)?)
        }
        Action::Select { id } => store.select(id),
        Action::Enable { id } => display(accounts::set_enabled(&store.get(id)?, true)?),
        Action::Disable { id } => display(accounts::set_enabled(&store.get(id)?, false)?),
        Action::Test { id, protocol } => {
            let profile = store.get(id)?;
            ensure!(profile.enabled, "This account is disabled");
            let selected: &[(Protocol, &str)] = match protocol {
                Probe::Imap => &[(Protocol::Imap, "IMAP")],
                Probe::Smtp => &[(Protocol::Smtp, "SMTP")],
                Probe::Both => &[(Protocol::Imap, "IMAP"), (Protocol::Smtp, "SMTP")],
            };
            for &(endpoint, name) in selected {
                accounts::test_connection(
                    Some(&profile),
                    &profile.settings,
                    &Default::default(),
                    endpoint,
                )
                .with_context(|| format!("{name} connection test failed"))?;
                println!("{name} authenticated");
            }
            Ok(())
        }
        Action::Remove {
            id,
            clear_received_cache,
        } => accounts::remove_with_cache(&store.get(id)?, clear_received_cache),
        Action::Cleanup {
            clear_received_cache,
        } => accounts::cleanup_credentials(clear_received_cache),
    }
}
