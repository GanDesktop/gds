//! Shared About content, independent of its dialog, page, or window host.

mod metadata;
#[cfg(test)]
mod tests;
mod view;

pub use crate::ui::metadata::{APPLICATIONS, Application, Credit};
#[cfg(test)]
use metadata::{DetailsPage, Section, display_url, is_back_key, is_http_url, localized};
pub use metadata::{HEIGHT, WIDTH};
pub use view::{About, AboutDialog, AboutDialogProps, AboutProps};

use zgui::include_css;
use zgui::view::install_stylesheet;

const ABOUT_SHEET: &str = "gds-ui-about";

const ABOUT_CSS: &str = include_css!("about.css");

fn install_about_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    install_stylesheet(ABOUT_SHEET, ABOUT_CSS);
}
