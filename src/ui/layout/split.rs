//! Standalone horizontal resize divider for multi-section vertical stacks.

mod handle;
mod state;
#[cfg(test)]
mod tests;

pub use handle::{SplitDivider, SplitDividerProps};
pub use state::{SplitRange, SplitVariant};

use zgui::include_css;

pub const KEY_STEP: f32 = 12.;

const SPLIT_SHEET: &str = "gds-ui-split";

const SPLIT_CSS: &str = include_css!("split.css");

pub(super) fn install_split_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(SPLIT_SHEET, SPLIT_CSS);
}
