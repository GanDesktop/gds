use anyhow::{Context, Result, ensure};
use mailparse::{MailAddr, addrparse};

pub(crate) fn mailbox(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        "Expected one email address on one line"
    );
    let parsed = addrparse(value)?;
    let [MailAddr::Single(a)] = &parsed[..] else {
        anyhow::bail!("Enter one email address")
    };
    let (local, domain) = a
        .addr
        .rsplit_once('@')
        .context("Address must include its domain")?;
    ensure!(
        !local.is_empty() && !domain.is_empty() && !domain.chars().any(char::is_whitespace),
        "Enter one email address including its domain"
    );
    Ok(a.addr.clone())
}
