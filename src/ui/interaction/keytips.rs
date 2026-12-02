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

use zgui::css;
use zgui::view::current_host;

pub use host::{KeytipBadge, KeytipBadgeProps, KeytipHost, KeytipHostProps};
#[cfg(test)]
use layout::{LabelSlot, place_labels, rects_intersect};
pub use registry::{
    DialogScopeId, HintPlacement, KeytipRegistry, StagedHint, anchor, anchor_when,
    bottom_corner_anchor, has_active_modal_scope, row_anchor, stage_shortcut,
    stage_shortcut_dynamic, trailing_before_anchor,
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

const SHEET: &str = css!(
    r#"
    .gds-keytip-host {
        display: contents;
    }

    .gds-keytip-overlay {
        position: fixed;
        inset: 0;
        pointer-events: none;
    }

    .gds-keytip-floating {
        position: fixed;
        pointer-events: none;
    }

    .gds-keytip-badge {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        padding: 1px 4px;
        border-radius: 4px;
        background: var(--gds-panel);
        border: 1px solid var(--gds-border);
        color: var(--gds-muted-foreground);
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-2xs, 10px);
        font-weight: 400;
        line-height: 1.2;
        white-space: nowrap;
        pointer-events: none;
        user-select: none;
    }

    .gds-keytip-suffix {
        display: inline-flex;
        align-items: center;
        flex-shrink: 0;
        overflow: hidden;
        pointer-events: none;
    }

    .gds-keytip-suffix__inner {
        display: inline-flex;
        align-items: center;
        flex-shrink: 0;
        pointer-events: none;
    }
    "#
);

fn install_keytip_stylesheet() {
    if current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-keytips", SHEET);
    }
}
