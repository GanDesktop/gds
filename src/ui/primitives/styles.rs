//! Shared Stylo CSS rules for GDS UI controls and surfaces.
//!
//! Theme palette, typography, and motion custom properties (`--gds-*` and
//! `--zui-*`) are installed per window by
//! [`crate::app::appearance::Appearance::install_window_sheet`]. This module
//! installs shared structural component classes, neutral hover rules, and
//! GDS's `1px` thin focus-contour contract once per window document.

use std::sync::OnceLock;

use zgui::view::install_stylesheet;
use zgui_ui::{
    ButtonStyle, InputGroupStyle, InputStyle, NativeSelectStyle, SelectStyle, SliderStyle,
    SwitchStyle, TextareaStyle,
};

const BASE_SHEET: &str = "gds-ui-base";

const STATIC_BASE_CSS: &str = r#"
:root {
    --gds-elevation-tooltip: 0 4px 12px color-mix(in srgb, var(--gds-shadow, #000000) 18%, transparent);
    --gds-elevation-toast: 0 6px 20px color-mix(in srgb, var(--gds-shadow, #000000) 24%, transparent);
    --gds-elevation-floating: 0 8px 24px color-mix(in srgb, var(--gds-shadow, #000000) 24%, transparent);
}

.gds-icon {
    display: inline-block;
    flex-shrink: 0;
    width: var(--gds-icon-size, 16px);
    height: var(--gds-icon-size, 16px);
    color: inherit;
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] {
    display: inline-flex;
    flex-direction: row;
    align-items: center;
    height: auto;
    gap: 4px;
    padding: 0;
    border-radius: 0;
    background-color: transparent;
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger {
    display: inline-flex;
    flex: 0 0 auto;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 32px;
    padding: 0 12px;
    border: none;
    border-radius: var(--gds-radius-control, 6px);
    background-color: transparent;
    color: var(--gds-muted-foreground);
    font-size: var(--gds-text-sm, 14px);
    font-weight: 500;
    box-shadow: none;
    cursor: pointer;
    user-select: none;
    transition:
        background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1)),
        color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger:hover {
    background-color: var(--gds-hover);
    color: var(--gds-foreground);
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger:active {
    background-color: var(--gds-pressed);
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger[data-state="active"],
.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger[data-state="active"]:hover,
.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger[data-state="active"]:active {
    background-color: var(--gds-selection);
    color: var(--gds-selection-foreground);
    border-color: transparent;
    box-shadow: none;
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger:focus:not(:focus-visible) {
    outline: none;
    box-shadow: none;
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger:focus-visible {
    outline: 1px solid var(--gds-primary);
    outline-offset: -1px;
    border-color: transparent;
    box-shadow: none;
}

.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger::after,
.gds-tab-bar.zui-tabs__list[data-variant="line"] .zui-tabs__trigger[data-state="active"]::after {
    display: none;
    opacity: 0;
}

.gds-tab-bar .gds-icon {
    flex: none;
}

.gds-surface {
    background: var(--gds-surface);
    color: var(--gds-surface-foreground);
    border: 1px solid var(--gds-border);
    border-radius: var(--gds-radius-control, 6px);
}

.gds-card-surface {
    background: var(--gds-panel);
    color: var(--gds-panel-foreground);
    border: 1px solid var(--gds-border);
    border-radius: var(--gds-radius-control, 6px);
    padding: var(--gds-content-padding, 12px);
}

.gds-glass-panel {
    position: relative;
    border-radius: 20px;
    border: 1px solid var(--gds-border);
    color: var(--gds-panel-foreground);
    background-color: var(
        --gds-glass-bg,
        color-mix(in srgb, var(--gds-panel) 70%, transparent)
    );
    box-shadow:
        0 12px 36px -10px color-mix(in srgb, var(--gds-shadow) 28%, transparent),
        0 2px 8px -2px color-mix(in srgb, var(--gds-shadow) 12%, transparent),
        inset 0 1px 0 0 color-mix(in srgb, var(--gds-panel-foreground) 12%, transparent);
}

.gds-content-container {
    display: flex;
    flex-direction: column;
    flex: 1 1 0px;
    min-width: 0;
    min-height: 0;
    padding: var(--gds-content-padding, 12px);
}

.gds-frame {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    border-radius: var(--gds-radius-window, 0px);
    border: 1px solid var(--gds-border);
    overflow: hidden;
    color: var(--gds-foreground);
    font-family: var(--gds-font-sans);
    font-size: var(--gds-text-sm, 14px);
}

.gds-frame-content {
    display: flex;
    flex-direction: column;
    flex: 1 1 0px;
    min-width: 0;
    min-height: 0;
    background: transparent;
}

.gds-toolbar {
    display: flex;
    flex-direction: row;
    align-items: center;
    height: var(--gds-toolbar-height, 48px);
    flex-shrink: 0;
}

.gds-footer {
    display: flex;
    flex-direction: row;
    align-items: center;
    height: var(--gds-footer-height, 32px);
    flex-shrink: 0;
}

.gds-sidebar {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    color: var(--gds-sidebar-foreground);
}

.gds-list-surface {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
}

.gds-list-surface:focus:not(:focus-visible),
.gds-region-surface:focus:not(:focus-visible),
.gds-focus-ring:focus:not(:focus-visible) {
    outline: none;
}

.gds-list-surface:focus-visible,
.gds-region-surface:focus-visible,
.gds-focus-ring:focus-visible,
.zui-scroll-area__viewport.zui-scroll-area__viewport:focus-visible,
.zui-dialog__dismiss.zui-dialog__dismiss:focus-visible {
    outline: 1px solid var(--gds-primary);
    outline-offset: -1px;
    box-shadow: none;
}

.zui-button .gds-icon,
.zui-button .gds-spinner {
    pointer-events: none;
    flex: none;
}

.zui-menu__item.zui-menu__item:not(.zui-menu__item--destructive):hover,
.zui-menu__item.zui-menu__item:not(.zui-menu__item--destructive):focus,
.zui-menu__item.zui-menu__item[data-state="open"]:not(.zui-menu__item--destructive),
.zui-select__item.zui-select__item[data-active="true"] {
    background-color: var(--gds-hover);
    color: var(--zui-color-popover-foreground);
}

.zui-menu__item.zui-menu__item:not(.zui-menu__item--destructive):active,
.zui-select__item.zui-select__item:active {
    background-color: var(--gds-pressed);
}

.zui-empty__title.zui-empty__title {
    font-size: var(--gds-text-md, 16px);
}

.zui-empty__description.zui-empty__description {
    font-size: var(--gds-text-sm, 14px);
}

.gds-disclosure {
    display: flex;
    flex-direction: column;
    width: 100%;
}

.gds-disclosure__trigger {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    background: transparent;
    border: none;
    padding: 4px 6px;
    border-radius: var(--gds-radius-control, 6px);
    color: var(--gds-foreground);
}

.gds-disclosure__trigger:hover {
    background: var(--gds-hover);
}

.gds-disclosure-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    color: inherit;
    transform: rotate(0deg);
    transition: transform var(--gds-motion-inline, 140ms) var(--gds-motion-ease-out, ease-out);
}

.gds-disclosure-icon[data-state="open"] {
    transform: rotate(90deg);
    color: inherit;
}

.gds-link {
    color: var(--gds-link);
    cursor: pointer;
    background: transparent;
    border: none;
    padding: 0;
}

.gds-shortcut-hint {
    display: inline-flex;
    flex-direction: row;
    align-items: center;
    gap: 16px;
}

.gds-tooltip-text {
    color: var(--gds-panel-foreground);
    font-size: var(--gds-text-sm, 14px);
}

.gds-timestamp,
.gds-clock {
    font-variant-numeric: tabular-nums;
}

.gds-field-placeholder {
    color: var(--gds-muted-foreground);
    font-size: var(--gds-text-sm, 14px);
}
"#;

fn base_css() -> &'static str {
    static SHEET_TEXT: OnceLock<String> = OnceLock::new();
    SHEET_TEXT.get_or_init(|| {
        let btn = ButtonStyle::CLASS;
        let inp = InputStyle::CLASS;
        let txt = TextareaStyle::CLASS;
        let grp = InputGroupStyle::CLASS;
        let sel = SelectStyle::CLASS;
        let nsel = NativeSelectStyle::CLASS;
        let sld = SliderStyle::CLASS;
        let sw = SwitchStyle::CLASS;

        format!(
            "{STATIC_BASE_CSS}
.zui-button.{btn},
.{inp}.{inp},
.{txt}.{txt},
.{grp}.{grp},
.{sel}.{sel},
.{nsel}.{nsel},
.{sw}.{sw} {{
    --zui-button-ring: 0 0 transparent;
    box-shadow: none;
}}

.zui-slider.{sld} > .zui-slider__track {{
    background-color: color-mix(in srgb, var(--gds-foreground) 14%, transparent);
}}

.zui-slider.{sld}:focus-visible > .zui-slider__thumb {{
    box-shadow: none;
    outline: 1px solid var(--gds-primary);
    outline-offset: 1px;
}}

.zui-button.{btn}:focus:not(:focus-visible) {{
    outline: none;
    box-shadow: none;
}}

.zui-button.{btn}[data-variant=\"ghost\"]:not([data-toggled=\"true\"]):not([data-active=\"true\"]):hover,
.zui-button.{btn}[data-variant=\"outline\"]:not([data-toggled=\"true\"]):not([data-active=\"true\"]):hover {{
    background-color: var(--gds-hover);
    color: inherit;
}}

.zui-button.{btn}[data-variant=\"ghost\"]:not([data-toggled=\"true\"]):not([data-active=\"true\"]):active,
.zui-button.{btn}[data-variant=\"outline\"]:not([data-toggled=\"true\"]):not([data-active=\"true\"]):active {{
    background-color: var(--gds-pressed);
    color: inherit;
}}

.zui-button.{btn}:focus-visible {{
    --zui-button-ring: 0 0 transparent;
    outline: 1px solid var(--gds-primary);
    outline-offset: -1px;
}}

.zui-button.{btn}[data-variant=\"ghost\"]:focus-visible,
.zui-button.{btn}[data-variant=\"secondary\"]:focus-visible,
.zui-button.{btn}[data-variant=\"link\"]:focus-visible {{
    border-color: transparent;
}}

.zui-button.{btn}[data-variant=\"default\"]:focus-visible {{
    border-color: transparent;
    outline: 1px solid var(--gds-primary-foreground);
    outline-offset: -1px;
}}

.zui-button.{btn}[data-variant=\"destructive\"]:focus-visible {{
    border-color: transparent;
    outline: 1px solid var(--gds-error-foreground);
    outline-offset: -1px;
}}

.{inp}.{inp}:focus,
.{inp}.{inp}:focus-visible,
.zui-input.zui-input:focus,
.zui-input.zui-input:focus-visible,
.{txt}.{txt}:focus,
.{txt}.{txt}:focus-visible,
.{grp}.{grp}:focus-within,
.{sel}.{sel}:focus,
.{sel}.{sel}:focus-visible,
.{nsel}.{nsel}:focus,
.{nsel}.{nsel}:focus-visible {{
    border-color: var(--gds-primary);
    box-shadow: none;
    outline: none;
}}

.{sw}.{sw}:focus:not(:focus-visible) {{
    outline: none;
    box-shadow: none;
}}

.{sw}.{sw}:focus-visible {{
    box-shadow: none;
    outline: 1px solid var(--gds-primary);
    outline-offset: 2px;
}}

.{inp}.{inp}:invalid:focus,
.{inp}.{inp}:invalid:focus-visible,
.{txt}.{txt}:invalid:focus,
.{txt}.{txt}:invalid:focus-visible,
.{grp}.{grp}[data-invalid=\"true\"],
.{sel}.{sel}:invalid:focus,
.{sel}.{sel}:invalid:focus-visible {{
    border-color: var(--gds-error);
    box-shadow: none;
}}
"
        )
    })
}

/// Install shared GDS structural CSS classes into the active `zgui` window document.
///
/// Safe to call repeatedly across components; installation is idempotent per document.
pub fn install_ui_stylesheets() {
    install_stylesheet(BASE_SHEET, base_css());
}
