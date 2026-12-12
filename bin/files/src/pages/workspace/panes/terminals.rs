//! Window-owned embedded terminal dock independent of folder navigation.

mod dock;
mod rail;
mod resize;
#[cfg(test)]
mod tests;
mod view;

use zgui::include_css;
use zgui::view::{current_host, install_stylesheet};

use super::super::state::context::Context;

const TERMINALS_SHEET: &str = "gds-files-workspace-terminals";

const TERMINALS_CSS: &str = include_css!("terminals.css");

fn install_terminals_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(TERMINALS_SHEET, TERMINALS_CSS);
    }
}

pub(in crate::pages::workspace) struct TerminalDock<'a>(pub &'a Context);
