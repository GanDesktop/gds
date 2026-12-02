//! Shared About content, independent of its dialog, page, or window host.

mod metadata;
#[cfg(test)]
mod tests;
mod view;

pub use crate::ui::metadata::{APPLICATIONS, Application, Credit};
#[cfg(test)]
use metadata::{DetailsPage, Section, display_url, is_back_key, is_http_url, localized};
pub use metadata::{HEIGHT, WIDTH};
pub use view::{
    About, About as AboutView, AboutDialog, AboutDialogProps, AboutProps,
    AboutProps as AboutViewProps, open_about_dialog,
};

use zgui::css;
use zgui::view::install_stylesheet;

const ABOUT_SHEET: &str = "gds-ui-about";

const ABOUT_CSS: &str = css!(
    r#"
    .gds-about {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        height: 100%;
        min-width: 0px;
        min-height: 0px;
        padding: 0px;
        gap: 0px;
        outline: none;
        color: var(--gds-foreground);
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-about__overview-scroll {
        flex: 1 1 0%;
        width: 100%;
        min-width: 0px;
        min-height: 0px;
        overflow-y: auto;
        overflow-x: hidden;
    }

    .gds-about__overview {
        display: flex;
        flex-direction: column;
        width: 100%;
        max-width: 480px;
        margin: 0px auto;
        min-width: 0px;
        padding: 22px 20px 20px 20px;
        box-sizing: border-box;
        gap: 12px;
    }

    .gds-about__hero {
        display: flex;
        flex-direction: column;
        align-items: center;
        text-align: center;
        gap: 6px;
        padding-bottom: 8px;
    }

    .gds-about__desktop-icon {
        width: 76px;
        height: 76px;
        flex-shrink: 0;
        object-fit: contain;
    }

    .gds-about__emblem {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 64px;
        height: 64px;
        margin-bottom: 4px;
        flex-shrink: 0;
        border-radius: 16px;
        background-color: var(--gds-primary-container);
        color: var(--gds-on-primary-container);
        border: 1px solid color-mix(in srgb, var(--gds-primary) 26%, var(--gds-border));
        box-shadow:
            0 6px 16px -6px color-mix(in srgb, var(--gds-shadow) 28%, transparent),
            inset 0 1px 0 0 color-mix(in srgb, var(--gds-on-primary-container) 12%, transparent);
    }

    .gds-about__emblem-svg {
        width: 34px;
        height: 34px;
        flex-shrink: 0;
        color: inherit;
    }

    .gds-about__title {
        font-size: var(--gds-text-lg, 20px);
        font-weight: 600;
        line-height: 1.25;
        color: var(--gds-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        max-width: 100%;
    }

    .gds-about__group {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0px;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background-color: var(--gds-control);
        color: var(--gds-control-foreground);
        overflow: hidden;
    }

    .gds-about__group > *:not(:first-child) {
        border-top: 1px solid var(--gds-border);
    }

    .gds-about__info-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        min-height: 42px;
        padding: 5px 6px 5px 14px;
        gap: 12px;
        min-width: 0px;
        box-sizing: border-box;
    }

    .gds-about__info-label {
        flex-shrink: 0;
        color: var(--gds-muted-foreground);
        font-size: var(--gds-text-sm, 14px);
        line-height: 1.35;
    }

    .gds-about__info-value-wrap {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: flex-end;
        flex: 1 1 0%;
        min-width: 0px;
        gap: 4px;
    }

    .gds-about__mono-value {
        min-width: 0px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        text-align: right;
        font-family: var(--gds-font-mono);
        font-size: var(--gds-text-sm, 14px);
        font-variant-numeric: tabular-nums;
        line-height: 1.35;
        color: var(--gds-control-foreground);
        user-select: text;
    }

    .zui-button.gds-icon-button.gds-about__copy-btn {
        color: var(--gds-muted-foreground);
    }

    .zui-button.gds-icon-button.gds-about__copy-btn:hover {
        color: var(--gds-control-foreground);
    }

    .zui-button.gds-icon-button.gds-about__copy-btn[data-copied="true"],
    .zui-button.gds-icon-button.gds-about__copy-btn[data-copied="true"]:hover {
        color: var(--gds-success);
    }

    .gds-about__links-grid {
        display: flex;
        flex-direction: row;
        align-items: stretch;
        width: 100%;
        min-width: 0px;
        gap: 8px;
    }

    .gds-about__link-card {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex: 1 1 0%;
        min-width: 0px;
        min-height: 40px;
        padding: 0px 14px;
        gap: 8px;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background-color: var(--gds-control);
        color: var(--gds-control-foreground);
        cursor: pointer;
        box-sizing: border-box;
        transition: background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, ease-out);
    }

    .gds-about__link-card:hover {
        background-color: var(--gds-control-hover);
    }

    .gds-about__link-card:active {
        background-color: var(--gds-control-pressed);
    }

    .gds-about__link-card:focus:not(:focus-visible) {
        outline: none;
    }

    .gds-about__link-card:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }

    .gds-about__nav-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        width: 100%;
        min-width: 0px;
        min-height: 42px;
        padding: 0px 13px 0px 14px;
        gap: 10px;
        background-color: transparent;
        color: var(--gds-control-foreground);
        cursor: pointer;
        box-sizing: border-box;
        transition: background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, ease-out);
    }

    .gds-about__nav-row:hover {
        background-color: var(--gds-control-hover);
    }

    .gds-about__nav-row:active {
        background-color: var(--gds-control-pressed);
    }

    .gds-about__nav-row:focus:not(:focus-visible) {
        outline: none;
    }

    .gds-about__nav-row:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }

    .gds-about__row-icon {
        flex-shrink: 0;
        color: var(--gds-muted-foreground);
    }

    .gds-about__row-label {
        flex: 1 1 0%;
        min-width: 0px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: var(--gds-text-sm, 14px);
        font-weight: 500;
        line-height: 1.35;
        color: var(--gds-control-foreground);
    }

    .gds-about__row-meta {
        flex-shrink: 0;
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        white-space: nowrap;
    }

    .gds-about__row-trailing {
        flex-shrink: 0;
        color: var(--gds-muted-foreground);
        transition: color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, ease-out);
    }

    .gds-about__link-card:hover .gds-about__row-trailing,
    .gds-about__nav-row:hover .gds-about__row-trailing,
    .gds-about__credit-row:hover .gds-about__row-trailing {
        color: var(--gds-control-foreground);
    }

    .gds-about__details-wrap {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        height: 100%;
        min-width: 0px;
        min-height: 0px;
    }

    .gds-about__subheader {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex-shrink: 0;
        height: var(--gds-toolbar-height, 48px);
        padding: 0px 48px 0px 10px;
        gap: 8px;
        min-width: 0px;
        border-bottom: 1px solid var(--gds-border);
        box-sizing: border-box;
    }

    .gds-about__subtitle {
        flex: 1 1 0%;
        min-width: 0px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: var(--gds-text-md, 16px);
        font-weight: 600;
        line-height: 1.25;
        color: var(--gds-foreground);
    }

    .gds-about__details {
        flex: 1 1 0%;
        width: 100%;
        min-width: 0px;
        min-height: 0px;
        overflow-y: auto;
        overflow-x: hidden;
    }

    .gds-about__details-inner {
        display: flex;
        flex-direction: column;
        width: 100%;
        max-width: 480px;
        margin: 0px auto;
        min-width: 0px;
        padding: 16px 20px 20px 20px;
        gap: 16px;
        box-sizing: border-box;
    }

    .gds-about__details-inner--license {
        padding: 16px 8px 20px 20px;
    }

    .gds-about__section {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0px;
        gap: 6px;
    }

    .gds-about__section-label {
        padding-left: 4px;
        font-size: var(--gds-text-xs, 12px);
        font-weight: 500;
        line-height: 1.3;
        color: var(--gds-muted-foreground);
    }

    .gds-about__author-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        min-height: 40px;
        padding: 8px 14px;
        gap: 10px;
        min-width: 0px;
        box-sizing: border-box;
    }

    .gds-about__author-name {
        flex: 1 1 0%;
        min-width: 0px;
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-control-foreground);
        overflow-wrap: anywhere;
        user-select: text;
    }

    .gds-about__credit-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        width: 100%;
        min-width: 0px;
        min-height: 46px;
        padding: 9px 14px;
        gap: 10px;
        background-color: transparent;
        color: var(--gds-control-foreground);
        cursor: pointer;
        box-sizing: border-box;
        transition: background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, ease-out);
    }

    .gds-about__credit-row:hover {
        background-color: var(--gds-control-hover);
    }

    .gds-about__credit-row:active {
        background-color: var(--gds-control-pressed);
    }

    .gds-about__credit-row:focus:not(:focus-visible) {
        outline: none;
    }

    .gds-about__credit-row:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }

    .gds-about__credit-static {
        display: flex;
        flex-direction: column;
        justify-content: center;
        min-height: 40px;
        padding: 8px 14px;
        min-width: 0px;
        box-sizing: border-box;
    }

    .gds-about__credit-copy {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        min-width: 0px;
        gap: 2px;
    }

    .gds-about__credit-name {
        font-size: var(--gds-text-sm, 14px);
        font-weight: 500;
        line-height: 1.3;
        color: var(--gds-control-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-about__credit-url {
        font-size: var(--gds-text-xs, 12px);
        line-height: 1.3;
        color: var(--gds-muted-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-about__license-header {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        padding: 10px 14px;
        border-bottom: 1px solid var(--gds-border);
    }

    .gds-about__license-id {
        font-size: var(--gds-text-sm, 14px);
        font-weight: 600;
        color: var(--gds-control-foreground);
    }

    .gds-about__license-body {
        padding: 14px;
        min-width: 0px;
    }

    .gds-about__license-text {
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        font-size: var(--gds-text-xs, 12px);
        line-height: 1.55;
        color: var(--gds-muted-foreground);
        user-select: text;
    }

    .zui-dialog.gds-dialog-content.gds-about-dialog,
    .zui-dialog.gds-about-dialog {
        height: 408px;
        max-height: calc(100vh - 32px);
        padding: 0px;
        gap: 0px;
        overflow: hidden;
    }

    .zui-dialog.gds-dialog-content.gds-about-dialog .zui-dialog__dismiss,
    .zui-dialog.gds-about-dialog .zui-dialog__dismiss {
        top: 10px;
        right: 10px;
        width: 32px;
        height: 32px;
        border-radius: 6px;
        color: var(--gds-muted-foreground);
        opacity: 1;
        cursor: pointer;
        transition:
            background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, ease-out),
            color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, ease-out);
    }

    .zui-dialog.gds-dialog-content.gds-about-dialog .zui-dialog__dismiss:hover,
    .zui-dialog.gds-about-dialog .zui-dialog__dismiss:hover {
        background-color: var(--gds-hover);
        color: var(--gds-foreground);
    }

    .zui-dialog.gds-dialog-content.gds-about-dialog .zui-dialog__dismiss:active,
    .zui-dialog.gds-about-dialog .zui-dialog__dismiss:active {
        background-color: var(--gds-pressed);
        color: var(--gds-foreground);
    }
    "#
);

fn install_about_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    install_stylesheet(ABOUT_SHEET, ABOUT_CSS);
}
