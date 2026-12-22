//! Workspace details sidebar pane, standalone properties window, and shared details layout.

use zgui::include_css;
use zgui::view::{current_host, install_stylesheet};

use super::artwork::install_artwork_stylesheet;

mod archive;
mod sidebar;
mod summary;
#[cfg(test)]
mod tests;
mod walkdir;
mod window;

#[cfg(test)]
pub(super) use summary::format_two_line_title;
pub(crate) use window::PropertiesWindows;
#[cfg(test)]
use {
    summary::{DetailsSelection, summarize_details_selection},
    walkdir::{
        DirectoryMeasurement, MultiDirSizeState, format_multi_dir_size, measure_local_directories,
    },
    window::{EntryState, Properties},
};

const DETAILS_SHEET: &str = "gds-files-workspace-details";

const DETAILS_CSS: &str = include_css!("details.css");

fn install_details_stylesheet() {
    install_artwork_stylesheet();
    if current_host().is_some() {
        install_stylesheet(DETAILS_SHEET, DETAILS_CSS);
    }
}
