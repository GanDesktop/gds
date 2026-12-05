//! Select the protocol once per message. Both cryptographic workers operate offline.
use crate::{
    entities::{
        identity::mailbox,
        protection::{self, Inspection, Protection, Scheme},
    },
    features::{openpgp, smime},
};
use anyhow::{Context, Result, ensure};
pub(crate) trait AccountScope {
    fn protection_scope(&self) -> Result<String>;
}
pub fn scope(a: &impl AccountScope) -> Result<String> {
    a.protection_scope()
}
pub fn seal(
    a: &impl AccountScope,
    choice: Protection,
    from: &str,
    to: &[String],
    bcc: &str,
    raw: Vec<u8>,
) -> Result<Vec<u8>> {
    if !choice.enabled() {
        return Ok(raw);
    }
    let owner = scope(a)?;
    let sender = mailbox(from)?;
    use mailparse::MailHeaderMap;
    let (headers, _) = mailparse::parse_headers(&raw)?;
    let authors = headers.get_all_values("From");
    ensure!(
        authors.len() == 1 && mailbox(&authors[0])?.eq_ignore_ascii_case(&sender),
        "The message From header must match the selected signing identity"
    );
    ensure!(
        choice.scheme != Scheme::Smime || !choice.encrypt || bcc.trim().is_empty(),
        "S/MIME exposes recipient certificate identifiers. Send blind recipients separate encrypted messages"
    );
    match choice.scheme {
        Scheme::OpenPgp => openpgp::seal(&owner, &sender, to, &raw, choice.sign, choice.encrypt),
        Scheme::Smime => smime::seal(&owner, &sender, to, &raw, choice.sign, choice.encrypt),
    }
}
pub fn inspect(a: &impl AccountScope, raw: &[u8], decrypt: bool) -> Result<Inspection> {
    let scheme = protection::detect(raw).context("Not a supported protected MIME message")?;
    let scope = scope(a)?;
    match scheme {
        Scheme::OpenPgp => openpgp::inspect(&scope, raw, decrypt),
        Scheme::Smime => smime::inspect(&scope, raw, decrypt),
    }
}
fn prefs() -> Result<rusqlite::Connection> {
    let db =
        rusqlite::Connection::open(crate::shared::data::data_dir()?.join("workspace.sqlite3"))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS crypto_lifetimes(scope TEXT PRIMARY KEY, seconds INTEGER NOT NULL)")?;
    Ok(db)
}
pub fn lifetime(a: &impl AccountScope) -> Result<u64> {
    use rusqlite::OptionalExtension;
    Ok(prefs()?
        .query_row(
            "SELECT seconds FROM crypto_lifetimes WHERE scope=?",
            [scope(a)?],
            |r| r.get::<_, u32>(0),
        )
        .optional()?
        .unwrap_or(60)
        .into())
}
pub fn set_lifetime(a: &impl AccountScope, value: u64) -> Result<()> {
    ensure!(
        [0, 60, 300].contains(&value),
        "Unsupported plaintext display duration"
    );
    prefs()?.execute(
        "INSERT OR REPLACE INTO crypto_lifetimes VALUES(?,?)",
        rusqlite::params![scope(a)?, i64::try_from(value)?],
    )?;
    Ok(())
}
