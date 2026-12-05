//! A POP-only source has its own versioned credential. It does not need an IMAP or SMTP login.
use super::{keyring, keyring_operation};
use anyhow::{Context, Result};
use uuid::Uuid;
const SCHEMA: &str = "io.github.GanDesktop.Mail.POP3";
fn attrs<'a>(id: &'a str, credential: &'a str) -> [(&'static str, &'a str); 3] {
    [
        ("xdg:schema", SCHEMA),
        ("profile", id),
        ("credential", credential),
    ]
}
pub(crate) fn put(id: Uuid, credential: Uuid, name: &str, password: &str) -> Result<()> {
    keyring_operation(async {
        let ring = keyring().await?;
        ring.create_item(
            &format!("GDS Mail · POP3 · {name}"),
            &attrs(&id.to_string(), &credential.to_string()),
            oo7::Secret::blob(password.as_bytes()),
            false,
        )
        .await?;
        Ok(())
    })
}
pub(crate) fn read(id: Uuid, credential: Uuid) -> Result<String> {
    keyring_operation(async {
        let ring = keyring().await?;
        let items = ring
            .search_items(&attrs(&id.to_string(), &credential.to_string()))
            .await?;
        let item = items
            .first()
            .context("No POP3 password in the desktop keyring")?;
        item.unlock().await?;
        Ok(String::from_utf8(item.secret().await?.as_bytes().to_vec())?)
    })
}
pub(crate) fn erase(id: Uuid, credential: &str) -> Result<()> {
    keyring_operation(async {
        keyring()
            .await?
            .delete(&attrs(&id.to_string(), credential))
            .await?;
        Ok(())
    })
}
