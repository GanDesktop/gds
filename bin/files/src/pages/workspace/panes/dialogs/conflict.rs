//! Transfer conflict dialog with directional source→destination comparison, progressive inline
//! rename with live collision validation, batch "apply to all" with dynamic button labels, and
//! contextual actions (Replace / Merge / Rename / Skip / Abort).

mod dialog;
mod form;
mod preview;
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests;

use zgui::include_css;
use zgui::view::install_stylesheet;

pub(in crate::pages::workspace) use dialog::render_conflict_dialog;

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use crate::features::file_operations::paste::{ConflictKind, EntryKind};
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use dialog::take_conflict_test_hooks;
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use form::initial_selection_end;

const CONFLICT_DIALOG_SHEET: &str = "gds-files-conflict-dialog";
const CONFLICT_DIALOG_CSS: &str = include_css!("conflict.css");

fn install_conflict_stylesheet() {
    if zgui::view::current_host().is_some() {
        install_stylesheet(CONFLICT_DIALOG_SHEET, CONFLICT_DIALOG_CSS);
    }
}
