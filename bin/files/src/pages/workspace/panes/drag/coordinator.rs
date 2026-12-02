//! Per-window drag-and-drop coordinator, lazy selection snapshots, spring-loading, and rejection tracking.

mod geometry;
mod registry;
mod session;
mod snapshot;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gds::ui::drag::DragOverlayState;
use zgui::prelude::*;
use zgui::reactive::RwSignal;

pub(in crate::pages::workspace) use geometry::SidebarGapSection;
pub(in crate::pages::workspace) use session::take_row_pointer_down;
pub(in crate::pages::workspace) use snapshot::FileDrag;

#[cfg(test)]
pub(super) use geometry::{
    CssRect, QUICK_ACCESS_GAP_EDGE_BAND, TAB_GAP_EDGE_BAND, resolve_list_gap,
};
pub(super) use geometry::{GapIndicator, QUICK_ACCESS_ZONE_KEY, SidebarGapTarget};
pub(super) use registry::TargetKind;
pub(super) use session::{
    DragRejectReason, clear_pending_drag_rejection, coordinator_for, install_coordinator,
    record_pending_drag_rejection,
};
#[cfg(test)]
pub(super) use session::{DragRejections, REJECT_CANCEL_WINDOW};
pub(super) use snapshot::{
    DragItem, DragSnapshot, FileDropOutcome, PREVIEW_VISIBLE_ITEMS, QuickAccessDragPreview,
    TabDragPreview, TabDropAction, WindowDragPayload,
};

use registry::DropRegistry;
use session::NativeDragState;
use snapshot::ArmedDrag;

pub(super) struct DragCoordinator {
    rejections: Rc<session::DragRejections>,
    row_pressed: Cell<bool>,
    overlay: DragOverlayState<WindowDragPayload>,
    armed: RefCell<Option<ArmedDrag>>,
    copy_modifier: RwSignal<bool, LocalStorage>,
    registry: DropRegistry,
    native: NativeDragState,
}

impl DragCoordinator {
    pub(super) fn new(rejections: Rc<session::DragRejections>) -> Self {
        Self {
            rejections,
            row_pressed: Cell::new(false),
            overlay: DragOverlayState::new(),
            armed: RefCell::new(None),
            copy_modifier: RwSignal::new_local(false),
            registry: DropRegistry::new(),
            native: NativeDragState::default(),
        }
    }

    fn set_copy_modifier(&self, copy: bool) {
        if self.copy_modifier.get_untracked() != copy {
            self.copy_modifier.set(copy);
        }
    }
}
