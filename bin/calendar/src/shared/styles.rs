//! Installs base calendar stylesheet tokens shared across views and widgets.

use zgui::{include_css, view::install_stylesheet};

const BASE_SHEET: &str = "gds-calendar-base";
const BASE_CSS: &str = include_css!("styles.css");

pub fn install() {
    install_stylesheet(BASE_SHEET, BASE_CSS);
}
