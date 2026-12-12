//! Headless end-to-end UI, geometry, zero-shock, animation and visual verification suite for GDS Mail.

pub(super) mod a11y;
pub(super) mod assertions;
pub(super) mod capture;
pub(super) mod driver;
pub(super) mod fixtures;
mod scenarios;

use std::{rc::Rc, sync::Arc};

use anyhow::{Result, bail};
use gds::app::ProcessResources;

use crate::features::transport::monitor::Hub;

pub(crate) fn run(mode: &str, common: &Rc<ProcessResources>, hub: Arc<Hub>) -> Result<()> {
    match mode {
        "driven" => scenarios::run_driven(common, hub, true),
        "audit" => scenarios::run_driven(common, hub, false),
        "gallery" => scenarios::run_gallery(common, hub),
        other => bail!("unsupported Mail E2E mode {other:?}"),
    }
}
