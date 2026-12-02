//! Resources retained by a GUI executable until its event loop and tracked work finish.
use super::Gds;
use crate::service::task_manager::{Scope, Supervisor};
use std::fmt::Write as _;
#[cfg(any(
    feature = "file-inspection",
    feature = "remote",
    feature = "system-fonts"
))]
use std::sync::Arc;
use std::sync::Mutex;

pub struct ProcessResources {
    pub supervisor: Supervisor,
    #[cfg(feature = "system-fonts")]
    pub fonts: Arc<crate::service::fonts::SystemFonts>,
    #[cfg(feature = "appearance")]
    pub desktop_appearance: crate::appearance::DesktopAppearance,
    #[cfg(feature = "logs")]
    pub logs: Option<crate::service::logs::Store>,
    #[cfg(feature = "file-inspection")]
    pub thumbnail_quota: Arc<crate::service::file_inspection::ExternalSemaphore>,
    #[cfg(feature = "remote")]
    pub keyring: Arc<crate::service::remote::keyring::Keyring>,
}

impl ProcessResources {
    /// # Errors
    /// Returns the I/O error if the process runtime cannot be created.
    pub fn new(
        inspect: bool,
        #[cfg(feature = "logs")] logs: Option<crate::service::logs::Store>,
    ) -> std::io::Result<Self> {
        Ok(Self {
            supervisor: Supervisor::new(inspect)?,
            #[cfg(feature = "system-fonts")]
            fonts: Arc::default(),
            #[cfg(feature = "appearance")]
            desktop_appearance: Default::default(),
            #[cfg(feature = "logs")]
            logs,
            #[cfg(feature = "file-inspection")]
            thumbnail_quota: Arc::default(),
            #[cfg(feature = "remote")]
            keyring: Arc::default(),
        })
    }

    /// Attach the UI root to the existing process runtime and service handles.
    pub fn install_gds(&self) -> Gds {
        Gds::install_inner(
            self.supervisor.scope(),
            #[cfg(feature = "ui")]
            self.logs.clone(),
            true,
            Some(self),
        )
    }

    /// Runs `body` with this process resource bundle and unconditionally shuts down the
    /// [`Supervisor`] before returning, including when pre-window preparation fails early.
    pub fn run_scoped<R>(
        self: &std::rc::Rc<Self>,
        body: impl FnOnce(&std::rc::Rc<Self>) -> R,
    ) -> R {
        let result = body(self);
        self.supervisor.shutdown();
        result
    }

    /// Formats the resources owned by this structure as an indented diagnostic tree.
    pub fn describe_tree(&self, indent: &str) -> String {
        let entries: Vec<(&str, &[&str])> = [
            Some(("Supervisor", &["Tokio Runtime", "Root Scope"][..])),
            #[cfg(feature = "logs")]
            Some((
                if self.logs.is_some() {
                    "Memory logs (enabled)"
                } else {
                    "Memory logs (disabled)"
                },
                &[][..],
            )),
            #[cfg(feature = "appearance")]
            Some(("Desktop appearance snapshot", &[][..])),
            #[cfg(feature = "system-fonts")]
            Some(("System fonts (Fontconfig and SVG database)", &[][..])),
            #[cfg(feature = "file-inspection")]
            Some(("External thumbnail quota", &[][..])),
            #[cfg(feature = "remote")]
            Some(("Keyring endpoint locks", &[][..])),
        ]
        .into_iter()
        .flatten()
        .collect();

        let mut out = String::new();
        for (index, (label, children)) in entries.iter().enumerate() {
            let last = index + 1 == entries.len();
            let connector = if last { "└──" } else { "├──" };
            let _ = writeln!(out, "{indent}{connector} {label}");
            let child_indent = if last { "    " } else { "│   " };
            for (child_index, child) in children.iter().enumerate() {
                let child_connector = if child_index + 1 == children.len() {
                    "└──"
                } else {
                    "├──"
                };
                let _ = writeln!(out, "{indent}{child_indent}{child_connector} {child}");
            }
        }
        out
    }
}

// zgui has one spawner for the entire host process. An embedded host without a
// process owner needs to retain its runtime across successive reactive roots.
enum BackgroundExecutor {
    Hosted,
    Embedded { _runtime: zgui::tokio::Installed },
}

pub(super) fn bind_background_executor(scope: &Scope, process_lifetime: bool) {
    static BINDING: Mutex<Option<BackgroundExecutor>> = Mutex::new(None);
    let mut binding = BINDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if binding.is_some() {
        return;
    }
    let result = if process_lifetime && let Some(handle) = scope.runtime_handle() {
        zgui::tokio::install_handle(handle.clone()).map(|_| BackgroundExecutor::Hosted)
    } else {
        zgui::tokio::install().map(|runtime| BackgroundExecutor::Embedded { _runtime: runtime })
    };
    match result {
        Ok(executor) => *binding = Some(executor),
        Err(zgui::tokio::Error::Spawner(_)) => *binding = Some(BackgroundExecutor::Hosted),
        Err(error) => tracing::error!(%error, "cannot start the embedded background executor"),
    }
}
