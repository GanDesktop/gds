//! Window chrome, filmstrip, filename entry and confirmation surfaces.

mod dialogs;
mod filmstrip;
mod metadata_dialog;
mod overlays;
mod shell;
mod styles;
#[cfg(test)]
mod tests;
mod toolbar;

pub(super) use shell::WorkspaceViewProps;
#[cfg(test)]
use shell::{DropTarget, select_drop_target};
pub(super) use toolbar::button;
