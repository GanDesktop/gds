//! Headless E2E startup entrypoints (`driven`, `audit`, `gallery`) behind `mail-e2e`.

use std::{rc::Rc, sync::Arc};

use anyhow::{Context, Result};
use gds::app::ProcessResources;

use crate::{features::transport::monitor::Hub, pages::mailbox::e2e};

/// Checks `GDS_E2E_MODE` and, when set to a headless E2E mode (`driven`, `audit`, `gallery`),
/// executes the Mail E2E harness instead of desktop startup.
pub(super) fn try_run() -> Option<Result<()>> {
    let mode = std::env::var("GDS_E2E_MODE").ok()?;
    if !matches!(mode.as_str(), "driven" | "audit" | "gallery") {
        return None;
    }
    Some(run(&mode))
}

fn run(mode: &str) -> Result<()> {
    let common =
        Rc::new(ProcessResources::new(false, None).context("Start Mail E2E task supervisor")?);
    let hub = Arc::new(Hub::new(common.supervisor.scope()));
    let result = e2e::run(mode, &common, hub.clone());
    hub.stop();
    common.supervisor.scope().cancel();
    // Background probes (e.g. external gpg checks) run on blocking threads that cannot be
    // interrupted synchronously; flush logs and exit promptly once E2E artifacts are written.
    match result {
        Ok(()) => std::process::exit(0),
        Err(error) => {
            eprintln!("[mail-e2e] fatal: {error:#}");
            std::process::exit(1);
        }
    }
}
