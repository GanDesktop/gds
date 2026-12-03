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
    .images-zoom, .images-frame-counter, .images-position, .images-muted {
        font-size: var(--gds-text-xs);
        color: var(--gds-muted-foreground);
    }
    .images-zoom {
        min-width: 38px;
        text-align: center;
        font-weight: 500;
    }
    .images-frame-counter {
        min-width: 44px;
        text-align: center;
        font-weight: 500;
        font-variant-numeric: tabular-nums;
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
    .images-eyedropper-pill {
        position: absolute;
        pointer-events: none;
        align-items: center;
        gap: 6px;
        padding: 4px 8px;
        border: 1px solid var(--gds-border);
        border-radius: 6px;
        background-color: var(--gds-panel);
        color: var(--gds-panel-foreground);
        font-size: var(--gds-text-xs);
        box-shadow: 0 3px 10px rgba(0, 0, 0, 0.22);
    }
    .images-eyedropper-swatch {
        width: 12px;
        height: 12px;
        flex: none;
        border-radius: 3px;
        border: 1px solid var(--gds-border);
    }
    .images-eyedropper-text {
        white-space: nowrap;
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
    .images-editor-panel, .images-playback-panel {
        width: 100%;
        gap: 10px;
    }
    .images-playback-section {
        width: 100%;
        gap: 8px;
    }
    .images-playback-header {
        width: 100%;
        align-items: center;
        justify-content: space-between;
        gap: 6px;
    }
    .images-playback-header .images-frame-counter {
        min-width: 0;
        text-align: right;
    }
    .images-playback-transport {
        width: 100%;
        align-items: center;
        justify-content: center;
        gap: 8px;
        padding: 4px 0;
    }
    .images-playback-scrubber {
        width: 100%;
    }
    .images-speed-row {
        width: 100%;
        align-items: center;
        justify-content: center;
        gap: 4px;
    }
    .images-speed-row .images-speed-chip {
        flex: 1 1 auto;
        min-width: 0;
        padding: 0 4px;
        font-size: 11px;
        font-variant-numeric: tabular-nums;
    }
    .images-frames-panel {
        min-height: 120px;
        max-height: 248px;
        flex: 0 1 auto;
        box-sizing: border-box;
        overflow: hidden;
    }
    .images-frames-panel > .images-heading {
        flex: none;
    }
    .images-frames-scroll {
        flex: 1 1 0%;
        width: 100%;
        min-height: 0;
        overflow-y: auto;
    }
    .images-frames-grid {
        width: 100%;
        flex-wrap: wrap;
        gap: 4px;
        padding-bottom: 2px;
    }
    .images-frame-card {
        position: relative;
        display: flex;
        align-items: center;
        justify-content: center;
        width: 43px;
        height: 43px;
        flex: none;
        padding: 2px;
        box-sizing: border-box;
        border: 1.5px solid var(--gds-border);
        border-radius: 5px;
        background-color: var(--gds-surface-container);
        cursor: pointer;
        overflow: hidden;
    }
    .images-frame-card:hover {
        border-color: var(--gds-outline);
        background-color: var(--gds-hover);
    }
    .images-frame-card-selected {
        border-color: var(--gds-primary);
        background-color: var(--gds-selection);
    }
    .images-frame-thumb {
        width: 100%;
        height: 100%;
        object-fit: contain;
        pointer-events: none;
    }
    .images-frame-badge {
        position: absolute;
        right: 2px;
        bottom: 2px;
        display: flex;
        align-items: center;
        justify-content: center;
        min-width: 13px;
        height: 13px;
        padding: 0 3px;
        border-radius: 3px;
        background-color: rgba(0, 0, 0, 0.58);
        color: white;
        font-size: 9px;
        font-weight: 600;
        line-height: 1;
        font-variant-numeric: tabular-nums;
        pointer-events: none;
    }
    .images-frame-card-selected .images-frame-badge {
        background-color: var(--gds-primary);
        color: var(--gds-primary-foreground);
    }
    .images-tool-section {
        --gds-icon-button-size: 24px;
        flex-direction: row;
        flex-wrap: wrap;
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
        min-height: 148px;
        max-height: 248px;
        flex: 0 1 auto;
        box-sizing: border-box;
        overflow: hidden;
    }
    .images-crop-ratios {
        flex-wrap: wrap;
        gap: 4px;
    }
    .images-crop-grid {
        gap: 4px;
        width: 100%;
    }
    .images-crop-grid-row {
        gap: 6px;
        width: 100%;
    }
    .images-crop-dim-item {
        flex: 1;
        min-width: 0;
        align-items: center;
        gap: 4px;
    }
    .images-crop-dim-item .gds-input-field {
        flex: 1;
        min-width: 0;
    }
    .images-crop-panel-actions {
        justify-content: flex-end;
    }
    .images-dialog-body {
        gap: 12px;
        width: 100%;
    }
    .images-dialog-divider {
        width: 100%;
        height: 1px;
        flex: none;
        background-color: var(--gds-border);
    }
    .images-export-section {
        gap: 8px;
        width: 100%;
    }
    .images-form-row {
        width: 100%;
        align-items: center;
        gap: 10px;
    }
    .images-form-label {
        width: 68px;
        flex: none;
        white-space: nowrap;
        font-size: var(--gds-text-xs);
        color: var(--gds-muted-foreground);
    }
    .images-form-control {
        flex: 1 1 0%;
        min-width: 0;
    }
    .images-input-unit {
        padding-right: 6px;
        font-size: var(--gds-text-xs);
        color: var(--gds-muted-foreground);
        user-select: none;
    }
    .images-dialog-select {
        display: flex;
        flex: 1 1 0%;
        min-width: 0;
    }
    .images-dialog-select .zui-select,
    .images-dialog-select .zui-select__trigger.images-dialog-select-trigger {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        width: 100%;
        min-width: 0;
        height: 32px;
        min-height: 32px;
        padding: 0 10px;
        background-color: var(--gds-content);
        color: var(--gds-foreground);
        border: 1px solid var(--gds-outline);
        border-radius: var(--gds-radius-control, 6px);
        box-shadow: none;
        outline: none;
    }
    .images-dialog-select .zui-select__trigger.images-dialog-select-trigger:focus,
    .images-dialog-select .zui-select__trigger.images-dialog-select-trigger:focus-visible {
        border-color: var(--gds-primary);
    }
    .images-dialog-select-value {
        flex: 1 1 0%;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        text-align: left;
    }
    .images-quality-row {
        flex: 1 1 0%;
        min-width: 0;
        align-items: center;
        gap: 10px;
    }
    .images-quality-slider {
        flex: 1 1 0%;
        min-width: 0;
    }
    .images-quality-value {
        width: 36px;
        flex: none;
        text-align: right;
        font-size: var(--gds-text-xs);
        font-variant-numeric: tabular-nums;
        color: var(--gds-foreground);
    }
    .images-dims-stack {
        width: 100%;
        align-items: stretch;
        gap: 6px;
    }
    .images-dims-fields {
        flex: 1 1 0%;
        min-width: 0;
        gap: 8px;
    }
    .images-dims-lock-rail {
        width: 32px;
        flex: none;
        align-items: center;
        justify-content: center;
        gap: 3px;
    }
    .images-lock-arm {
        width: 16px;
        flex: 1 1 0%;
        align-self: flex-start;
        box-sizing: border-box;
    }
    .images-lock-arm-top {
        margin-top: 15px;
        border-top: 1px solid var(--gds-border);
        border-right: 1px solid var(--gds-border);
        border-top-right-radius: 4px;
    }
    .images-lock-arm-bottom {
        margin-bottom: 15px;
        border-bottom: 1px solid var(--gds-border);
        border-right: 1px solid var(--gds-border);
        border-bottom-right-radius: 4px;
    }
    .images-lock-arm-active {
        border-color: var(--gds-primary);
    }
    .images-export-row {
        width: 100%;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
    }
    .images-export-toggle-label {
        font-size: var(--gds-text-sm);
        color: var(--gds-foreground);
    }
    .images-export-summary {
        padding: 9px 12px;
        border: 1px solid var(--gds-border);
        border-radius: 8px;
        background-color: var(--gds-surface-container);
    }
    .images-export-size-value {
        font-size: var(--gds-text-sm);
        font-weight: 600;
        font-variant-numeric: tabular-nums;
        color: var(--gds-foreground);
    }
    .images-export-estimate-val {
        align-items: center;
        gap: 6px;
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
    .images-filmstrip-sort {
        width: 100%;
        flex: none;
        align-items: center;
        justify-content: space-between;
        gap: 4px;
        padding: 0 2px 4px 2px;
        border-bottom: 1px solid var(--gds-border);
    }
    .images-sort-chip {
        padding: 0 6px;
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
