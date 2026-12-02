//! Workspace details sidebar pane, standalone properties window, and shared details layout.

use zgui::css;
use zgui::view::{current_host, install_stylesheet};

use super::artwork::install_artwork_stylesheet;

mod sidebar;
mod summary;
#[cfg(test)]
mod tests;
mod walkdir;
mod window;

#[cfg(test)]
pub(super) use summary::format_two_line_title;
pub(crate) use window::PropertiesWindows;
#[cfg(test)]
use {
    summary::{DetailsSelection, summarize_details_selection},
    walkdir::{
        DirectoryMeasurement, MultiDirSizeState, format_multi_dir_size, measure_local_directories,
    },
    window::{EntryState, Properties},
};

const DETAILS_SHEET: &str = "gds-files-workspace-details";

const DETAILS_CSS: &str = css!(
    r#"
    .gds-files-details {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
        overflow: hidden;
        box-sizing: border-box;
        background: transparent;
        border-left: 1px solid var(--gds-border);
    }

    .gds-files-details__scroll {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
        overflow-y: auto;
        overflow-x: hidden;
    }

    .gds-files-details__empty {
        flex: 1 1 0%;
        align-items: center;
        justify-content: center;
        gap: 10px;
        padding: 20px;
        background: transparent;
        border-left: 1px solid var(--gds-border);
    }

    .gds-files-details__empty-icon {
        width: 28px;
        height: 28px;
        color: var(--gds-muted-foreground);
    }

    .gds-files-details__empty-text {
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-muted-foreground);
        text-align: center;
    }

    .gds-files-details__content {
        display: flex;
        flex-direction: column;
        flex: 0 0 auto;
        width: 100%;
        min-width: 0;
    }

    .gds-files-details__hero {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0;
        flex-shrink: 0;
        align-items: center;
        gap: 10px;
        padding: 14px 14px 12px 14px;
        box-sizing: border-box;
        border-bottom: 1px solid var(--gds-border);
    }

    .gds-files-details__body {
        display: flex;
        flex-direction: column;
        flex: 0 0 auto;
        width: 100%;
        min-width: 0;
        padding: 12px 14px 14px 14px;
        gap: 12px;
        box-sizing: border-box;
    }

    .gds-files-details__fallback-slot {
        width: 64px;
        height: 64px;
        flex-shrink: 0;
    }

    .gds-files-details__thumb-wrap {
        position: relative;
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        height: 168px;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background: var(--gds-surface-container-low, var(--gds-surface));
        box-sizing: border-box;
        overflow: hidden;
        flex-shrink: 0;
        color: var(--gds-muted-foreground);
    }

    .gds-files-details__thumb.gds-thumbnail {
        width: 100%;
        height: 100%;
    }

    .gds-files-details__thumb-wrap > .gds-files-artwork-badge {
        right: 6px;
        bottom: 6px;
    }

    .gds-files-details__title-slot {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        min-width: 0;
        height: calc(44px * var(--gds-font-scale, 1));
        flex-shrink: 0;
        overflow: hidden;
    }

    .gds-files-details__title-trigger.zui-tooltip__trigger {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        max-width: 100%;
        min-width: 0;
        max-height: 100%;
        overflow: hidden;
    }

    .gds-files-details__title {
        display: block;
        width: 100%;
        min-width: 0;
        max-height: calc(44px * var(--gds-font-scale, 1));
        font-size: var(--gds-text-md, 16px);
        line-height: calc(22px * var(--gds-font-scale, 1));
        font-weight: 600;
        color: var(--gds-foreground);
        text-align: center;
        white-space: normal;
        overflow-wrap: anywhere;
        overflow: hidden;
    }

    .gds-files-details__rows {
        gap: 8px;
    }

    .gds-files-details__row {
        display: flex;
        flex-direction: row;
        align-items: baseline;
        justify-content: space-between;
        gap: 12px;
    }

    .gds-files-details__label {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        flex-shrink: 0;
    }

    .gds-files-details__value {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-foreground);
        text-align: right;
        min-width: 0;
        overflow-wrap: anywhere;
    }

    .gds-files-details__tags-section {
        gap: 8px;
        padding-top: 10px;
        border-top: 1px solid var(--gds-border);
    }

    .gds-files-details__comment-text {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-foreground);
        text-align: left;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
    }

    .gds-files-details__tags-list {
        display: flex;
        flex-direction: row;
        flex-wrap: wrap;
        gap: 6px;
    }

    .gds-files-details__tag-chip {
        padding: 2px 8px;
        border-radius: 999px;
        font-size: var(--gds-text-xs, 12px);
        background: var(--gds-surface);
        border: 1px solid var(--gds-border);
        color: var(--gds-foreground);
    }

    .gds-files-properties-root {
        display: flex;
        flex-direction: column;
        width: 100%;
        height: 100%;
        min-width: 0;
        min-height: 0;
    }

    .gds-files-properties-root:focus {
        outline: none;
    }

    .gds-files-properties-window {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
        overflow: hidden;
        background-color: var(--gds-content-bg, var(--gds-content));
    }

    .gds-files-properties-state {
        flex: 1 1 0%;
        min-height: 220px;
        align-items: center;
        justify-content: center;
        gap: 10px;
        padding: 24px;
    }
    "#
);

fn install_details_stylesheet() {
    install_artwork_stylesheet();
    if current_host().is_some() {
        install_stylesheet(DETAILS_SHEET, DETAILS_CSS);
    }
}
