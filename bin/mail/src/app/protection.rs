use crate::{
    entities::protection::{Protection, Scheme},
    features::{openpgp, protection, transport::Account},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::Subcommand;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};
#[derive(Subcommand)]
pub(super) enum Command {
    /// List public keys and explicitly verified mailbox fingerprints.
    Keys,
    /// Generate an identity key. Read its private-key passphrase from standard input.
    Generate {
        email: String,
    },
    Import {
        file: PathBuf,
    },
    /// Export an ASCII-armored public key to a new file.
    Export {
        fingerprint: String,
        file: PathBuf,
    },
    /// Back up a private key with symmetric encryption. Read the backup passphrase from stdin.
    Backup {
        fingerprint: String,
        file: PathBuf,
    },
    Restore {
        file: PathBuf,
    },
    Revoke {
        fingerprint: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Verify the fingerprint out-of-band first. Use --own for a sending identity.
    Bind {
        email: String,
        fingerprint: String,
        #[arg(long)]
        own: bool,
    },
    Unbind {
        email: String,
        #[arg(long)]
        own: bool,
    },
    Seal {
        input: PathBuf,
        output: PathBuf,
        #[arg(long)]
        sender: String,
        #[arg(long)]
        recipient: Vec<String>,
        #[arg(long)]
        sign: bool,
        #[arg(long)]
        encrypt: bool,
        #[arg(long, value_enum, default_value = "open-pgp")]
        scheme: Scheme,
    },
    Inspect {
        input: PathBuf,
        #[arg(long)]
        decrypt: bool,
        #[arg(long, requires = "decrypt")]
        save_content: Option<PathBuf>,
    },
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut v)?;
    ensure!(v.len() as u64 <= limit, "File exceeds operation limit");
    Ok(v)
}
fn password() -> Result<String> {
    use std::io::IsTerminal;
    ensure!(
        !std::io::stdin().is_terminal(),
        "Use the key manager for hidden passphrase entry, or provide a passphrase on standard input"
    );
    let mut v = String::new();
    std::io::stdin().take(8193).read_to_string(&mut v)?;
    ensure!(v.len() <= 8192, "Passphrase input too long");
    Ok(v.trim_end_matches(['\r', '\n']).into())
}
fn write(path: &Path, value: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(value)?;
    f.as_file().sync_all()?;
    f.persist_noclobber(path)?;
    Ok(())
}
pub(super) fn run(a: &Account, cmd: Command) -> Result<()> {
    let owner = protection::scope(a)?;
    let key = |r| openpgp::run(&owner, r);
    let value = match cmd {
        Command::Keys => key(json!({"action":"list"}))?,
        Command::Generate { email } => {
            key(json!({"action":"generate","email":email,"password":password()?}))?
        }
        Command::Import { file } => {
            key(json!({"action":"import","data":STANDARD.encode(read(&file,8*1024*1024)?)}))?
        }
        Command::Restore { file } => key(
            json!({"action":"restore","data":STANDARD.encode(read(&file,8*1024*1024)?),"password":password()?}),
        )?,
        Command::Revoke {
            fingerprint,
            confirm,
        } => {
            ensure!(confirm, "Confirm permanent revocation");
            key(json!({"action":"revoke","fingerprint":fingerprint}))?
        }
        Command::Export { fingerprint, file } => {
            let v = key(json!({"action":"export","fingerprint":fingerprint}))?;
            write(
                &file,
                &STANDARD.decode(v.as_str().context("Missing public key")?)?,
            )?;
            Value::Null
        }
        Command::Backup { fingerprint, file } => {
            let v =
                key(json!({"action":"backup","fingerprint":fingerprint,"password":password()?}))?;
            write(
                &file,
                &STANDARD.decode(v.as_str().context("Missing key backup")?)?,
            )?;
            Value::Null
        }
        Command::Bind {
            email,
            fingerprint,
            own,
        } => key(
            json!({"action":"bind","email":email,"fingerprint":fingerprint,"kind":if own{"own"}else{"contact"}}),
        )?,
        Command::Unbind { email, own } => {
            key(json!({"action":"unbind","email":email,"kind":if own{"own"}else{"contact"}}))?
        }
        Command::Seal {
            input,
            output,
            sender,
            recipient,
            sign,
            encrypt,
            scheme,
        } => {
            ensure!(sign || encrypt, "Choose signing or encryption");
            ensure!(
                !encrypt || !recipient.is_empty(),
                "Choose an encryption recipient"
            );
            let bytes = protection::seal(
                a,
                Protection {
                    sign,
                    encrypt,
                    scheme,
                },
                &sender,
                &recipient,
                "",
                read(&input, 32 * 1024 * 1024)?,
            )?;
            write(&output, &bytes)?;
            Value::Null
        }
        Command::Inspect {
            input,
            decrypt,
            save_content,
        } => {
            let r = protection::inspect(a, &read(&input, 48 * 1024 * 1024)?, decrypt)?;
            if let Some(path) = save_content {
                write(
                    &path,
                    r.content
                        .as_deref()
                        .context("No verified or decrypted MIME entity available")?,
                )?;
            }
            serde_json::to_value(r)?
        }
    };
    if !value.is_null() {
        println!("{}", serde_json::to_string_pretty(&value)?);
    }
    Ok(())
}
