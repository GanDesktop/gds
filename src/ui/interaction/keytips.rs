//! Passive `Ctrl` / `Alt` hold-to-reveal shortcut hints (`shortcuts.md` §3, `motion.md`).
//!
//! Controls that own a binding stage it at their bounds while mounted. Holding `Ctrl` or `Alt`
//! immediately reveals compact suffix badges without intercepting key events (`pointer-events: none`),
//! strips the held modifier prefix (`Ctrl+R` -> `R`, `Ctrl+Shift+Tab` -> `Shift+Tab`, `Alt+A` -> `A`),
//! suppresses background workspace hints while a modal [`DialogScopeId`] is active, and clears all
//! hints immediately on modifier release or window focus loss.

mod host;
mod layout;
mod registry;
mod suffix;
#[cfg(test)]
mod tests;

use zgui::include_css;
use zgui::view::current_host;

pub use host::{KeytipHost, KeytipHostProps};
#[cfg(test)]
use layout::{LabelSlot, place_labels, rects_intersect};
pub use registry::{
    DialogScopeId, HintPlacement, KeytipRegistry, StagedHint, anchor, anchor_when,
    has_active_modal_scope, stage_shortcut, stage_shortcut_dynamic,
};
pub(crate) use registry::{ModalRegistration, register_occlusion_surface};
#[cfg(test)]
use registry::{held_after_key_down, held_after_key_up, scope_allows};
pub use suffix::{KeytipSuffix, KeytipSuffixProps};

const LABEL_PADDING_X: f32 = 4.0;
const LABEL_PADDING_Y: f32 = 1.0;
const LABEL_TEXT_SIZE: f32 = 10.0;
const LABEL_LINE_HEIGHT: f32 = 1.2;
const EDGE_INSET: f32 = 1.0;
pub const SUFFIX_DURATION_MS: u64 = 140;
const SUFFIX_GAP: f32 = 6.0;
const LABEL_GAP: f32 = 2.0;
const EDGE_MARGIN: f32 = 4.0;
const LABEL_SEPARATION: f32 = 2.0;
const TRAILING_INSET: f32 = 4.0;

const SHEET: &str = include_css!("keytips.css");

fn install_keytip_stylesheet() {
    if current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-keytips", SHEET);
    }
}
