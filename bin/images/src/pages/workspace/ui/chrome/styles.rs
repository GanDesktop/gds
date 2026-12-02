//! Stylesheet rules for the GDS Images workspace chrome, canvas overlays, and inspector.

use zgui::css;

pub(super) const WORKSPACE_CSS: &str = css!(
    r#"
    .images-root, .images-body, .images-center {
        display: flex;
        flex: 1 1 0%;
        min-width: 0;
        min-height: 0;
        width: 100%;
        height: 100%;
        overflow: hidden;
    }
    .images-root, .images-center {
        flex-direction: column;
    }
    .images-center {
        position: relative;
    }
    .images-body, .images-toolbar, .images-tools, .images-footer {
        display: flex;
        flex-direction: row;
    }
    .images-toolbar {
        align-items: center;
        width: 100%;
        height: 100%;
        flex: 1 1 0%;
        min-width: 0;
        gap: 4px;
    }
    .images-title {
        flex: 1 1 0%;
        min-width: 0;
        margin: 0 6px;
    }
    .images-location {
        width: 100%;
        height: 34px;
        align-items: center;
        border: 1px solid var(--gds-border);
        border-radius: 6px;
        overflow: hidden;
    }
    .images-filename {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-width: 0;
        padding: 0 8px;
        height: 100%;
        justify-content: center;
        cursor: pointer;
        font-weight: 500;
    }
    .images-filename, .images-entry-label text, .images-value {
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }
    .images-tools, .images-footer {
        align-items: center;
        gap: 4px;
    }
    .images-tools {
        flex: none;
    }
    .images-zoom, .images-position, .images-muted {
        font-size: var(--gds-text-xs);
        color: var(--gds-muted-foreground);
    }
    .images-zoom {
        min-width: 38px;
        text-align: center;
        font-weight: 500;
    }
    .images-position {
        width: 100%;
        text-align: center;
    }
    .images-separator {
        width: 1px;
        height: 14px;
        margin: 0 2px;
        background-color: var(--gds-border);
    }

    .images-filmstrip {
        width: 100%;
        height: 100%;
        justify-content: center;
        align-items: center;
        padding: 8px;
        gap: 6px;
        overflow: hidden;
    }
    .images-filmstrip-track {
        width: 100%;
        gap: 4px;
    }
    .images-entry {
        display: flex;
        width: 100%;
        height: 54px;
        flex: none;
        align-items: center;
        flex-direction: row;
        gap: 8px;
        padding: 0 4px;
        border: 1px solid transparent;
        border-radius: 6px;
        cursor: pointer;
        overflow: hidden;
    }
    .images-entry:hover {
        background-color: var(--gds-hover);
    }
    .images-entry.images-active {
        border-color: var(--gds-primary);
        background-color: var(--gds-selection);
    }
    .images-rail .images-entry {
        height: 42px;
        padding: 0;
        justify-content: center;
    }
    .images-entry-label {
        gap: 2px;
        flex: 1;
        min-width: 0;
        overflow: hidden;
        font-size: var(--gds-text-xs);
        font-weight: 500;
    }
    .images-hidden {
        display: none;
    }
    .images-thumb {
        width: 38px;
        height: 38px;
        flex: none;
        border-radius: 4px;
        overflow: hidden;
        object-fit: cover;
        background-color: var(--gds-surface-container);
    }
    .images-thumb .gds-thumbnail__img {
        object-fit: cover;
    }

    .images-viewport {
        position: relative;
        overflow: hidden;
        flex: 1 1 0%;
        width: 100%;
        min-height: 0;
    }
    .images-checker {
        position: absolute;
        inset: 0;
        width: 100%;
        height: 100%;
        pointer-events: none;
    }
    .images-tile, .images-outline, .images-handle, .images-scrim {
        position: absolute;
        pointer-events: none;
    }
    .images-outline, .images-handle {
        border: 1px solid var(--gds-primary);
    }
    .images-scrim {
        background-color: rgba(0, 0, 0, 0.533);
    }
    .images-marquee {
        border-style: dashed;
        background-color: color-mix(in srgb, var(--gds-primary) 14%, transparent);
    }
    .images-handle {
        background-color: white;
    }
    .images-dashed {
        border-style: dashed;
    }
    .images-member {
        opacity: 0.65;
    }
    .images-line-selection {
        position: absolute;
        pointer-events: none;
        border-top: 1.5px dashed var(--gds-primary);
        transform-origin: 0 0;
    }
    .images-loading-pill {
        position: absolute;
        bottom: 16px;
        left: 16px;
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        padding: 6px 12px;
        border: 1px solid var(--gds-border);
        border-radius: 6px;
        background-color: var(--gds-panel);
        color: var(--gds-panel-foreground);
        font-size: var(--gds-text-xs);
        pointer-events: none;
    }
    .images-empty {
        position: relative;
        width: 100%;
        height: 100%;
        align-items: center;
        justify-content: center;
        gap: 12px;
        padding: 24px;
    }
    .images-empty-icon .gds-icon, .images-banner > .gds-icon {
        color: var(--gds-muted-foreground);
        flex: none;
    }
    .images-empty-title {
        font-size: var(--gds-text-md);
        font-weight: 600;
    }
    .images-empty-help {
        text-align: center;
        max-width: 360px;
        color: var(--gds-muted-foreground);
    }
    .images-empty-actions, .images-banner {
        align-items: center;
        gap: 8px;
    }
    .images-empty-actions {
        justify-content: center;
        flex-wrap: wrap;
    }
    .images-empty-banner-slot {
        position: absolute;
        top: 16px;
        left: 16px;
        right: 16px;
        justify-content: center;
        pointer-events: none;
    }
    .images-banner {
        pointer-events: auto;
        max-width: 100%;
        padding: 6px 6px 6px 12px;
        border: 1px solid var(--gds-border);
        border-radius: 8px;
        background-color: var(--gds-panel);
        color: var(--gds-panel-foreground);
        font-size: var(--gds-text-xs);
    }
    .images-banner-text {
        min-width: 0;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }
    .images-crop-actions {
        position: absolute;
        align-items: center;
        padding: 4px;
        gap: 6px;
        border: 1px solid var(--gds-border);
        border-radius: 6px;
        background-color: var(--gds-panel);
    }
    .images-text-editor {
        position: absolute;
        width: 248px;
        max-width: calc(100% - 16px);
        max-height: calc(100% - 16px);
        padding: 0;
        gap: 0;
        overflow: hidden;
        border: 1px solid var(--gds-outline);
        border-radius: 8px;
        color: var(--gds-panel-foreground);
        background-color: var(--gds-panel);
        box-shadow: 0 3px 12px rgba(0, 0, 0, 0.22);
    }
    .images-text-editor .zui-field.gds-textarea-field {
        width: 100%;
        height: 58px;
        min-height: 0;
        flex: 1 1 auto;
        padding: 8px 10px;
        border: 0;
        border-radius: 0;
        color: var(--gds-panel-foreground);
        background-color: var(--gds-panel);
    }
    .images-text-actions {
        flex: none;
        justify-content: flex-end;
        align-items: center;
        gap: 6px;
        padding: 5px 7px;
        border-top: 1px solid var(--gds-border);
        background-color: var(--gds-surface-container);
    }

    .images-inspector {
        height: 100%;
        flex: none;
        position: relative;
        min-width: 0;
        overflow: hidden;
        border-left: 1px solid var(--gds-border);
    }
    .images-inspector-scroll {
        height: 100%;
        width: 100%;
        overflow-y: auto;
    }
    .images-inspector-inner {
        padding: 12px 10px 12px 12px;
        gap: 10px;
    }
    .images-tool-section {
        --gds-icon-button-size: 24px;
        flex-direction: row;
        align-items: center;
        gap: 1px;
    }
    .images-tool-section + .images-tool-section {
        border-top: 1px solid var(--gds-border);
        margin-top: 6px;
        padding-top: 6px;
    }
    .images-inspector-group {
        border-top: 1px solid var(--gds-border);
        padding-top: 10px;
        gap: 6px;
    }
    .images-fields {
        gap: 0;
    }
    .images-inspector-group, .images-heading {
        font-size: var(--gds-text-xs);
        line-height: 18px;
    }
    .images-heading {
        font-weight: 600;
        color: var(--gds-muted-foreground);
    }
    .images-picker-popover, .images-size-popover {
        padding: 10px;
        gap: 8px;
        background-color: var(--gds-panel);
        border: 1px solid var(--gds-border);
        border-radius: 8px;
        box-shadow: 0 6px 20px rgba(0, 0, 0, 0.24);
    }
    .images-picker-popover {
        width: 208px;
    }
    .images-size-popover {
        width: 162px;
    }
    .images-style-panel {
        height: 140px;
        flex: 0 0 140px;
        min-height: 140px;
        box-sizing: border-box;
        overflow: hidden;
    }
    .images-style-panel > .images-heading {
        flex: none;
    }
    .images-style-scroll {
        flex: 1 1 0%;
        width: 100%;
        min-height: 0;
        overflow-y: auto;
    }
    .images-object-actions .images-muted {
        margin-left: auto;
    }
    .images-style-empty {
        font-size: var(--gds-text-xs);
        color: var(--gds-muted-foreground);
    }
    .images-field-row {
        width: 100%;
        height: 28px;
        min-width: 0;
        flex: none;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        font-size: var(--gds-text-xs);
        font-weight: 400;
        line-height: 18px;
        --gds-control-height: 26px;
    }
    .images-field-label {
        flex: none;
        white-space: nowrap;
        color: var(--gds-muted-foreground);
    }
    .images-style-options {
        align-items: center;
        gap: 2px;
        flex: none;
    }
    .images-size-input {
        align-items: center;
        gap: 6px;
    }
    .images-size-input .gds-input-field {
        min-width: 0;
        flex: 1;
    }
    .images-chip {
        display: flex;
        flex: none;
        align-items: center;
        justify-content: center;
        height: 24px;
        min-width: 20px;
        padding: 0 3px;
        border: 1px solid var(--gds-border);
        border-radius: 4px;
        cursor: pointer;
        font-size: var(--gds-text-xs);
        white-space: nowrap;
    }
    .images-chip:hover {
        background-color: var(--gds-hover);
    }
    .images-custom-size {
        min-width: 42px;
        padding: 0 4px;
        gap: 2px;
    }
    .images-chip-selected {
        background-color: var(--gds-selection);
        border-color: var(--gds-primary);
    }
    .images-palette-row {
        gap: 0;
    }
    .images-swatch-button {
        width: 18px;
        height: 24px;
        display: flex;
        flex: none;
        align-items: center;
        justify-content: center;
        cursor: pointer;
    }
    .images-swatch {
        display: flex;
        flex: none;
        align-items: center;
        justify-content: center;
        width: 14px;
        height: 14px;
        background-color: var(--gds-content);
        border: 1px solid var(--gds-border);
        border-radius: 50%;
    }
    .images-swatch-button:hover .images-swatch {
        border-color: var(--gds-foreground);
    }
    .images-swatch-selected .images-swatch, .images-swatch-button:focus-visible .images-swatch {
        outline: 2px solid var(--gds-foreground);
        outline-offset: 1px;
    }
    .images-swatch-wheel {
        border: 0;
        background-color: transparent;
    }
    .images-swatch-wheel-paint {
        width: 100%;
        height: 100%;
        pointer-events: none;
    }
    .images-swatch-button:hover .images-swatch-wheel {
        outline: 1px solid var(--gds-foreground);
        outline-offset: 1px;
    }
    .images-swatch-selected .images-swatch-wheel,
    .images-swatch-button:focus-visible .images-swatch-wheel {
        outline: 2px solid var(--gds-foreground);
        outline-offset: 1px;
    }
    .images-value {
        min-width: 0;
    }
    .images-color-controls {
        gap: 6px;
    }
    .images-current-color {
        width: 16px;
        height: 16px;
        border: 1px solid var(--gds-border);
        border-radius: 3px;
        flex: none;
    }
    .images-wheel {
        align-self: center;
        width: 160px;
        max-width: 100%;
        height: 160px;
        flex: none;
        cursor: crosshair;
    }
    .images-wheel:focus-visible {
        outline: 2px solid var(--gds-primary);
    }
    .images-wheel-paint {
        width: 100%;
        height: 100%;
        pointer-events: none;
    }

    .images-inspector .zui-button.gds-icon-button[data-tool][data-toggled="true"] {
        background-color: var(--gds-primary);
        color: var(--gds-primary-foreground);
    }
    .images-inspector-slot {
        flex: none;
        overflow: hidden;
        height: 100%;
    }
    .images-overlay-clip, .images-overlay-origin {
        position: absolute;
        pointer-events: none;
    }
    .images-overlay-clip {
        overflow: hidden;
    }
    .images-field-row .gds-search-choice-button {
        flex: 0 1 auto;
        min-width: 0;
        max-width: 100%;
        height: 24px;
    }
    "#
);
