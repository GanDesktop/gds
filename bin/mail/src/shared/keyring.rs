use anyhow::{Context, Result, ensure};
use gds::service::task_manager::Scope;
use std::{future::Future, sync::Mutex};

// Secret Service is called by synchronous CLI commands, folder workers and blocking
// UI tasks. They share the executable's executor until all of those workers have joined.
static EXECUTOR: Mutex<Option<Scope>> = Mutex::new(None);

pub(crate) struct Session;

impl Session {
    pub(crate) fn bind(scope: Scope) -> Result<Self> {
        let mut executor = EXECUTOR.lock().expect("mail keyring executor");
        ensure!(executor.is_none(), "Mail keyring executor is already bound");
        *executor = Some(scope);
        Ok(Self)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        EXECUTOR.lock().expect("mail keyring executor").take();
    }
}

pub(crate) fn keyring_operation<T>(action: impl Future<Output = Result<T>>) -> Result<T> {
    let scope = EXECUTOR
        .lock()
        .expect("mail keyring executor")
        .clone()
        .context("Mail keyring executor is unavailable")?;
    scope.block_on_named("Mail Secret Service", action)?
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
