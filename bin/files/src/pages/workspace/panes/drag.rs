//! Native tab reordering, pointer/OS drag-and-drop, spring-loading, and lazy file drag snapshots.

mod coordinator;
mod files;
mod sidebar;
#[cfg(test)]
mod tests;

use std::{path::PathBuf, rc::Rc};

use gds::ui::{IconName, drag::ExternalFileDrop};
use zgui::prelude::{AnyView, Attrs, NodeRef};
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view;
use zgui::view::{EventCx, events};

pub(in crate::pages::workspace) use coordinator::{SidebarGapSection, take_row_pointer_down};

use super::super::state::{context::Context, model::Row};
use coordinator::{WindowDragPayload, coordinator_for};

pub(in crate::pages::workspace) struct DragHost<'a>(pub &'a Context);

impl DragHost<'_> {
    pub(in crate::pages::workspace) fn install_coordinator(&self) {
        coordinator::install_coordinator(self.0);
    }

    /// Window-level floating preview portal for in-window file and tab drags.
    ///
    /// Mounted once on the Files workspace pane so tab previews stay visible on non-directory views
    /// (Recent, Favorites, Trash, Network) and survive spring-loaded folder switches.
    pub(in crate::pages::workspace) fn drag_overlay(&self) -> AnyView {
        files::install_drag_preview_stylesheet();
        let sidebar_presentation = self.0.sidebar_presentation();
        let coord = coordinator_for(self.0);
        let payload_overlay =
            coord.render_overlay(move |payload, position, copy_mode| match payload {
                WindowDragPayload::Files(drag) => {
                    files::render_file_drag_card(drag, position, copy_mode)
                }
                WindowDragPayload::Tab(preview) => {
                    sidebar::render_tab_ghost(preview, position, sidebar_presentation)
                }
                WindowDragPayload::QuickAccess(preview) => {
                    sidebar::render_quick_access_ghost(preview, position, sidebar_presentation)
                }
            });
        let gap_overlay = sidebar::render_sidebar_gap_overlay(coord.sidebar_gap_signal());
        AnyView::new(view! {
            {payload_overlay}
            {gap_overlay}
        })
    }

    pub(in crate::pages::workspace) fn background_drop_target(&self, view: AnyView) -> AnyView {
        files::background_drop_target(self.0, view)
    }

    pub(in crate::pages::workspace) fn terminal_drop_target_attrs(
        &self,
        node: NodeRef,
        is_visible: impl Fn() -> bool + 'static,
        on_internal_drop: impl Fn(&[PathBuf]) + 'static,
        on_external_drop: UnsyncCallback<ExternalFileDrop>,
    ) -> Attrs {
        files::terminal_drop_target_attrs(
            self.0,
            node,
            Rc::new(is_visible),
            Rc::new(on_internal_drop),
            on_external_drop,
        )
    }

    pub(in crate::pages::workspace) fn drag_active(&self) -> Signal<bool, LocalStorage> {
        coordinator_for(self.0).is_drag_active()
    }

    pub(in crate::pages::workspace) fn cancel_active_drag(&self) -> bool {
        let had_overlay = coordinator_for(self.0).cancel_active_drag();
        let had_sources = !self.0.drag().sources.is_empty_untracked();
        if (had_overlay || had_sources) && !self.0.drag().native_active.get() {
            self.0.drag().sources.clear();
        }
        had_overlay || had_sources
    }

    pub(in crate::pages::workspace) fn file_drag_target(
        &self,
        view: AnyView,
        destination: PathBuf,
    ) -> AnyView {
        files::file_drag_target(self.0, view, destination, None)
    }

    pub(in crate::pages::workspace) fn sidebar_file_drag_target(
        &self,
        view: AnyView,
        destination: PathBuf,
        section: SidebarGapSection,
    ) -> AnyView {
        files::file_drag_target(self.0, view, destination, Some(section))
    }

    pub(in crate::pages::workspace) fn unsupported_file_drop_target(
        &self,
        view: AnyView,
    ) -> AnyView {
        files::unsupported_file_drop_target(self.0, view, None)
    }

    pub(in crate::pages::workspace) fn sidebar_unsupported_file_drop_target(
        &self,
        view: AnyView,
        section: SidebarGapSection,
    ) -> AnyView {
        files::unsupported_file_drop_target(self.0, view, Some(section))
    }

    pub(in crate::pages::workspace) fn file_row_drag(&self, view: AnyView, row: &Row) -> AnyView {
        files::file_row_drag(self.0, view, row)
    }

    pub(in crate::pages::workspace) fn mouse_navigation(
        &self,
        event: &mut EventCx<'_, events::PointerDown>,
    ) {
        files::mouse_navigation(self.0, event);
    }

    pub(in crate::pages::workspace) fn draggable_tab(
        &self,
        view: AnyView,
        id: u64,
        pinned: bool,
    ) -> AnyView {
        sidebar::draggable_tab(self.0, view, id, pinned)
    }

    pub(in crate::pages::workspace) fn tabs_drop_zone_attrs(&self) -> Attrs {
        sidebar::tabs_drop_zone_attrs(self.0)
    }

    pub(in crate::pages::workspace) fn quick_access_drop_zone(&self, view: AnyView) -> AnyView {
        sidebar::quick_access_drop_zone(self.0, view)
    }

    pub(in crate::pages::workspace) fn draggable_quick_access(
        &self,
        view: AnyView,
        path: PathBuf,
        label: String,
        icon: IconName,
    ) -> AnyView {
        sidebar::draggable_quick_access(self.0, view, path, label, icon)
    }
}
