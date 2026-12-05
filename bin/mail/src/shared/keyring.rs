use anyhow::{Context, Result};
use std::future::Future;

// All callers are either a blocking application task or a synchronous CLI command.
pub(crate) fn keyring_operation<T>(action: impl Future<Output = Result<T>>) -> Result<T> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        return handle.block_on(action);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(action)
}

pub(crate) async fn keyring() -> Result<oo7::Keyring> {
    let keyring = oo7::Keyring::new()
        .await
        .context("Open the desktop Secret Service keyring")?;
    keyring
        .unlock()
        .await
        .context("Unlock the desktop keyring to use this account")?;
    Ok(keyring)
}
