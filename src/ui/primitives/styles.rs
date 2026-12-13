//! Shared Stylo CSS rules for GDS UI controls and surfaces.
//!
//! Theme palette, typography, and motion custom properties (`--gds-*` and
//! `--zui-*`) are installed per window by
//! [`crate::app::appearance::Appearance::install_window_sheet`]. This module
//! installs shared structural component classes, neutral hover rules, and
//! GDS's `1px` thin focus-contour contract once per window document.

use std::sync::OnceLock;

use zgui::include_css;
use zgui::view::install_stylesheet;
use zgui_ui::{
    ButtonStyle, InputGroupStyle, InputStyle, NativeSelectStyle, SelectStyle, SliderStyle,
    SwitchStyle, TextareaStyle,
};

const BASE_SHEET: &str = "gds-ui-base";

const STATIC_BASE_CSS: &str = include_css!("styles.css");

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
/// Safe to call repeatedly across components and headless reactive scopes; when no window
/// `ViewHost` is active, this is a no-op rather than panicking.
pub fn install_ui_stylesheets() {
    if zgui::view::current_host().is_some() {
        install_stylesheet(BASE_SHEET, base_css());
    }
}

#[cfg(test)]
mod tests {
    use super::install_ui_stylesheets;

    #[test]
    fn install_ui_stylesheets_is_noop_without_active_view_host() {
        zgui::reactive::install().ok();
        let scope = zgui::reactive::Mounted::new();
        scope.with(|| {
            install_ui_stylesheets();
        });
        scope.unmount();
    }
}
