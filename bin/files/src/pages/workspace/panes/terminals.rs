//! Window-owned embedded terminal dock independent of folder navigation.

mod dock;
mod rail;
mod resize;
#[cfg(test)]
mod tests;
mod view;

use zgui::css;
use zgui::view::{current_host, install_stylesheet};

use super::super::state::context::Context;

const TERMINALS_SHEET: &str = "gds-files-workspace-terminals";

const TERMINALS_CSS: &str = css!(
    r#"
    .gds-files-terminal-dock {
        display: flex;
        flex-direction: column;
        width: 100%;
        flex-shrink: 0;
        min-height: 0;
        min-width: 0;
        background: transparent;
        overflow: hidden;
    }

    .gds-split__trailing .gds-files-terminal-dock {
        height: 100% !important;
        flex: 1 1 0%;
    }

    .gds-split__trailing .gds-files-terminal-handle-slot {
        display: none;
    }

    .gds-files-terminal-handle-slot {
        position: relative;
        height: 7px;
        width: 100%;
        flex-shrink: 0;
        display: flex;
        align-items: center;
        cursor: ns-resize;
        user-select: none;
    }

    .gds-files-terminal-handle__bg {
        position: absolute;
        inset: 0;
        display: flex;
        flex-direction: row;
        pointer-events: none;
    }

    .gds-files-terminal-handle__bg-left {
        height: 100%;
        flex-shrink: 0;
        background: var(--gds-sidebar-bg, var(--gds-sidebar));
        border-right: 1px solid var(--gds-border);
        box-sizing: border-box;
    }

    .gds-files-terminal-handle__bg-right {
        flex: 1 1 0%;
        height: 100%;
        background: var(--gds-content-bg, var(--gds-content));
    }

    .gds-files-terminal-handle__line {
        position: relative;
        width: 100%;
        height: 1px;
        background: var(--gds-border);
        z-index: 1;
        transition:
            height var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1)),
            background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }

    .gds-files-terminal-handle-slot:hover .gds-files-terminal-handle__line,
    .gds-files-terminal-handle-slot[data-dragging="true"] .gds-files-terminal-handle__line,
    .gds-files-terminal-handle-slot:focus-visible .gds-files-terminal-handle__line {
        height: 2px;
        background: var(--gds-primary);
    }

    .gds-files-terminal-handle-slot:focus-visible {
        outline: none;
    }

    .gds-files-terminal-header {
        display: flex;
        flex-direction: row;
        align-items: stretch;
        width: 100%;
        height: var(--gds-terminal-header-height, 40px);
        flex-shrink: 0;
        box-sizing: border-box;
    }

    .gds-files-terminal-header__left {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex-shrink: 0;
        height: 100%;
        min-width: 0;
        padding-left: var(--gds-sidebar-padding, 10px);
        background: var(--gds-sidebar-bg, var(--gds-sidebar));
        border-right: 1px solid var(--gds-border);
        color: var(--gds-muted-foreground);
        box-sizing: border-box;
    }

    .gds-files-terminal-header__title-wrap {
        flex: 1 1 0%;
        min-width: 0;
        overflow: hidden;
    }

    .gds-files-terminal-header__right {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex: 1 1 0%;
        height: 100%;
        min-width: 0;
        padding: 0 var(--gds-terminal-content-inset, 12px);
        gap: 4px;
        background: var(--gds-content-bg, var(--gds-content));
        box-sizing: border-box;
    }

    .gds-files-terminal-header__active-wrap {
        flex: 1 1 0%;
        min-width: 0;
        overflow: hidden;
        display: flex;
        align-items: center;
    }

    .gds-files-terminal-header__active-wrap .zui-tooltip__trigger {
        display: flex;
        min-width: 0;
        max-width: 100%;
        overflow: hidden;
    }

    .gds-files-terminal-header__active-title {
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        min-width: 0;
    }

    .gds-files-terminal-body {
        display: flex;
        flex-direction: row;
        flex: 1 1 0%;
        min-width: 0;
        min-height: 0;
        overflow: hidden;
    }

    .gds-files-terminal-rail {
        display: flex;
        flex-direction: column;
        flex-shrink: 0;
        height: 100%;
        min-width: 0;
        min-height: 0;
        overflow-y: auto;
        overflow-x: hidden;
        padding: var(--gds-sidebar-padding, 10px);
        gap: 4px;
        background: var(--gds-sidebar-bg, var(--gds-sidebar));
        color: var(--gds-sidebar-foreground);
        border-right: 1px solid var(--gds-border);
        box-sizing: border-box;
    }

    .gds-files-terminal-rail:focus:not(:focus-visible) {
        outline: none;
    }

    .gds-files-terminal-rail:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }

    .gds-files-terminal-row {
        position: relative;
        width: 100%;
        flex-shrink: 0;
        min-width: 0;
    }

    .gds-files-terminal-row > .zui-tooltip__trigger {
        display: block;
        width: 100%;
        min-width: 0;
    }

    .gds-files-terminal-pane {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        height: 100%;
        min-width: 0;
        min-height: 0;
        background: var(--gds-content-bg, var(--gds-content));
    }

    .gds-files-terminal-pane__surface {
        flex: 1 1 0%;
        width: 100%;
        height: 100%;
        min-width: 0;
        min-height: 0;
    }

    .gds-files-terminal-empty {
        flex: 1 1 0%;
        width: 100%;
        height: 100%;
        padding: var(--gds-terminal-content-inset, 12px);
        background: transparent;
        color: var(--gds-muted-foreground);
        font-size: var(--gds-text-sm, 14px);
        box-sizing: border-box;
    }

    .gds-files-terminal-rename-body {
        display: flex;
        flex-direction: column;
        gap: 12px;
    }

    .gds-files-terminal-rename-title {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
    }
    "#
);

fn install_terminals_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(TERMINALS_SHEET, TERMINALS_CSS);
    }
}

pub(in crate::pages::workspace) struct TerminalDock<'a>(pub &'a Context);
