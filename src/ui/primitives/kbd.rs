//! Keyboard keycap primitive wrapping `zgui_ui::Kbd` with GDS tokens.

use zgui::prelude::*;
use zgui::view::current_host;
use zgui::{component, include_css, view};
use zgui_ui::{KbdGroupProps as ZuiKbdGroupProps, KbdProps as ZuiKbdProps, KbdStyle};

const ZUI_KBD_SHEET: &str = "zui-kbd";
const KBD_SHEET: &str = "gds-ui-kbd";
const KBD_CSS: &str = include_css!("kbd.css");

fn install_kbd_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_KBD_SHEET, KbdStyle::CSS);
        zgui::view::install_stylesheet(KBD_SHEET, KBD_CSS);
    }
}

/// Renders a single non-interactive keyboard keycap (e.g. `Ctrl`, `K`, `Esc`).
#[component]
pub fn Kbd(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_kbd_stylesheet();
    view! {
        ZuiKbd(class = "gds-kbd", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Groups multiple [`Kbd`] keycaps pressed together or in sequence.
#[component]
pub fn KbdGroup(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_kbd_stylesheet();
    view! {
        ZuiKbdGroup(class = "gds-kbd-group", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}
