//! Window-owned remote sessions and credential/host-key approval dialogs.

mod model;
mod sessions;
mod ui;
mod workflow;

pub(crate) use model::Intent;
pub(crate) use ui::Connector;
