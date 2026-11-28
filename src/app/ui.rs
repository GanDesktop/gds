//! Shared presentation services independent of native window ownership.
use zgui::reactive::Owner;

use super::task_manager::Tasks;
use crate::service::logs::Store;
use crate::ui::IconThemeRegistry;

/// Application UI service registry anchored to [`Gds`](super::Gds).
pub struct Ui {
    logs: Logs,
    icon_theme: IconThemeRegistry,
}

impl Ui {
    pub(super) fn new(store: Option<Store>, owner: Owner, tasks: Tasks) -> Self {
        Self {
            logs: Logs { store },
            icon_theme: IconThemeRegistry::new(owner, tasks),
        }
    }

    pub fn logs(&self) -> &Logs {
        &self.logs
    }

    pub fn icon_theme(&self) -> &IconThemeRegistry {
        &self.icon_theme
    }
}

/// Access to the process-wide diagnostic log collector when enabled.
pub struct Logs {
    store: Option<Store>,
}

impl Logs {
    pub fn is_enabled(&self) -> bool {
        self.store.is_some()
    }

    pub fn store(&self) -> Option<Store> {
        self.store.clone()
    }
}
