//! Transfer conflict dialog with directional source→destination comparison, progressive inline
//! rename with live collision validation, batch "apply to all" with dynamic button labels, and
//! contextual actions (Replace / Merge / Rename / Skip / Abort).

mod dialog;
mod form;
mod preview;
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests;

use zgui::css;
use zgui::view::install_stylesheet;

pub(in crate::pages::workspace) use dialog::render_conflict_dialog;

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use crate::features::file_operations::paste::{ConflictKind, EntryKind};
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use dialog::take_conflict_test_hooks;
#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
use form::initial_selection_end;

const CONFLICT_DIALOG_SHEET: &str = "gds-files-conflict-dialog";
const CONFLICT_DIALOG_CSS: &str = css!(
    r#"
    .zui-dialog.gds-dialog-content.gds-files-conflict-modal,
    .zui-dialog.gds-dialog-content.gds-files-conflict-modal[data-size="md"] {
        width: 540px;
        max-width: calc(100vw - 32px);
    }

    .gds-files-conflict {
        display: flex;
        flex-direction: column;
        gap: 14px;
        width: 100%;
        min-width: 0px;
        outline: none;
    }

    .gds-files-conflict__title-row {
        display: flex;
        flex-direction: row;
        align-items: flex-start;
        gap: 8px;
        min-width: 0px;
        padding-right: 28px;
    }

    .gds-files-conflict__title-icon {
        flex-shrink: 0;
        margin-top: 2px;
        color: var(--gds-foreground);
    }

    .gds-files-conflict__title-icon[data-tone="primary"] {
        color: var(--gds-primary);
    }

    .gds-files-conflict__title-icon[data-tone="danger"] {
        color: var(--gds-error);
    }

    .gds-files-conflict__title-text {
        flex: 1 1 0%;
        min-width: 0px;
        overflow-wrap: anywhere;
    }

    .gds-files-conflict__context {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 6px 10px;
        border-radius: var(--gds-radius-control, 6px);
        background: var(--gds-surface);
        border: 1px solid var(--gds-border);
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        min-width: 0px;
    }

    .gds-files-conflict__context-location {
        flex: 1 1 0%;
        min-width: 0px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-files-conflict__context-remaining {
        flex-shrink: 0;
        font-weight: 500;
        color: var(--gds-foreground);
    }

    .gds-files-conflict__compare {
        display: flex;
        flex-direction: column;
        gap: 6px;
        min-width: 0px;
    }

    .gds-files-conflict__card {
        display: flex;
        flex-direction: row;
        align-items: flex-start;
        gap: 10px;
        padding: 10px 12px;
        border-radius: var(--gds-radius-control, 6px);
        border: 1px solid var(--gds-border);
        background: var(--gds-surface-container-low, var(--gds-surface));
        min-width: 0px;
    }

    .gds-files-conflict__card[data-at-risk="true"] {
        border-left: 3px solid var(--gds-error);
    }

    .gds-files-conflict__card[data-merge-target="true"] {
        border-left: 3px solid var(--gds-primary);
    }

    .gds-files-conflict__card-icon {
        flex-shrink: 0;
        margin-top: 2px;
        color: var(--gds-muted-foreground);
    }

    .gds-files-conflict__card-body {
        display: flex;
        flex-direction: column;
        gap: 2px;
        flex: 1 1 0%;
        min-width: 0px;
    }

    .gds-files-conflict__card-head {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 6px;
        flex-wrap: wrap;
        min-width: 0px;
    }

    .gds-files-conflict__card-role {
        font-size: var(--gds-text-xs, 12px);
        font-weight: 600;
        color: var(--gds-muted-foreground);
    }

    .gds-files-conflict__badge {
        padding: 1px 6px;
        border-radius: 999px;
        border: 1px solid var(--gds-border);
        background: var(--gds-surface);
        color: var(--gds-primary);
        font-size: var(--gds-text-xs, 12px);
        font-weight: 500;
    }

    .gds-files-conflict__badge[data-tone="muted"] {
        color: var(--gds-muted-foreground);
    }

    .gds-files-conflict__card-name {
        font-size: var(--gds-text-sm, 14px);
        font-weight: 500;
        color: var(--gds-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-files-conflict__card-meta {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-files-conflict__connector {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: center;
        gap: 6px;
        color: var(--gds-muted-foreground);
        font-size: var(--gds-text-xs, 12px);
        padding: 0px 4px;
    }

    .gds-files-conflict__connector[data-tone="danger"] {
        color: var(--gds-error);
    }

    .gds-files-conflict__connector[data-tone="primary"] {
        color: var(--gds-primary);
    }

    .gds-files-conflict__rename {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 10px 12px;
        border-radius: var(--gds-radius-control, 6px);
        border: 1px solid var(--gds-border);
        background: var(--gds-surface);
        min-width: 0px;
    }

    .gds-files-conflict__rename-head {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        min-width: 0px;
    }

    .gds-files-conflict__rename-label {
        font-size: var(--gds-text-xs, 12px);
        font-weight: 600;
        color: var(--gds-foreground);
    }

    .gds-files-conflict__error {
        margin: 0px;
        color: var(--gds-error);
        font-size: var(--gds-text-xs, 12px);
    }

    .gds-files-conflict__batch {
        display: flex;
        flex-direction: column;
        gap: 4px;
        min-width: 0px;
    }

    .gds-files-conflict__apply-all {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-foreground);
    }

    .gds-files-conflict__actions {
        display: flex;
        flex-direction: row;
        flex-wrap: wrap;
        align-items: center;
        justify-content: flex-end;
        gap: 8px;
        width: 100%;
    }

    .gds-files-conflict__spacer {
        flex: 1 1 0%;
    }
    "#
);

fn install_conflict_stylesheet() {
    if zgui::view::current_host().is_some() {
        install_stylesheet(CONFLICT_DIALOG_SHEET, CONFLICT_DIALOG_CSS);
    }
}
