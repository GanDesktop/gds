//! Local S/MIME certificate management, including organizational enrollment and renewal.
use crate::features::{protection, smime, transport::Account};
use anyhow::{Result, ensure};
use clap::{Subcommand, ValueEnum};
use std::{
    io::{self, IsTerminal, Read},
    path::PathBuf,
};
#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Kind {
    Root,
    Intermediate,
    Contact,
    Identity,
    Issued,
    Crl,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Intermediate => "intermediate",
            Self::Contact => "contact",
            Self::Identity => "identity",
            Self::Issued => "issued",
            Self::Crl => "crl",
        }
    }
}
#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Purpose {
    Sign,
    Encrypt,
}
#[derive(Subcommand)]
pub(super) enum Command {
    List,
    /// Import PEM/DER, an issuer CRL, or a PKCS#12 identity (passphrase via stdin).
    Import {
        #[arg(value_enum)]
        kind: Kind,
        path: PathBuf,
    },
    /// Generate a local private key and write a PKCS#10 request for the issuing organization.
    Request {
        address: String,
        output: PathBuf,
    },
    Select {
        fingerprint: String,
        address: String,
        #[arg(value_enum)]
        purpose: Purpose,
    },
    Distrust {
        fingerprint: String,
    },
    /// Write an encrypted identity backup. Pipe a new, nonempty passphrase through stdin.
    Export {
        fingerprint: String,
        output: PathBuf,
    },
}
fn password() -> Result<String> {
    ensure!(
        !io::stdin().is_terminal(),
        "Pipe the PKCS#12 passphrase through standard input"
    );
    let mut s = String::new();
    io::stdin().take(16385).read_to_string(&mut s)?;
    ensure!(s.len() <= 16384, "Passphrase too long");
    Ok(s.trim_end_matches(['\r', '\n']).to_owned())
}
pub(super) fn run(a: &Account, cmd: Command) -> Result<()> {
    let scope = protection::scope(a)?;
    let result = match cmd {
        Command::List => serde_json::to_value(smime::list(&scope)?)?,
        Command::Import { kind, path } => {
            let pass = if matches!(kind, Kind::Identity) {
                password()?
            } else {
                String::new()
            };
            serde_json::json!({"fingerprint":smime::import(&scope,kind.name(),&smime::read_file(&path)?,&pass)?})
        }
        Command::Request { address, output } => {
            let bytes = smime::request(&scope, &address)?;
            smime::save_new(&output, &bytes)?;
            serde_json::json!({"created":true})
        }
        Command::Select {
            fingerprint,
            address,
            purpose,
        } => {
            smime::select(
                &scope,
                &fingerprint,
                &address,
                match purpose {
                    Purpose::Sign => "sign",
                    Purpose::Encrypt => "encrypt",
                },
            )?;
            serde_json::json!({"selected":fingerprint})
        }
        Command::Distrust { fingerprint } => {
            smime::distrust(&scope, &fingerprint)?;
            serde_json::json!({"untrusted":fingerprint})
        }
        Command::Export {
            fingerprint,
            output,
        } => {
            smime::save_new(&output, &smime::export(&scope, &fingerprint, &password()?)?)?;
            serde_json::json!({"exported":true})
        }
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
