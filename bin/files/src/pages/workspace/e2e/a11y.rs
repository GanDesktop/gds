//! Accessibility tree queries for headless Files E2E runs, delegating core tree ingestion to
//! `gds::e2e::a11y`.

use gds::e2e::a11y::{ResolvedNode, SemanticStore as SharedSemanticStore};
use zgui::geom::{Css, CssPx, Point};
use zgui::platform::AppHandler;
use zgui::vocab::Role;
use zgui_platform_headless::{Harness, OffscreenSurface};

#[derive(Default)]
pub(super) struct SemanticStore(SharedSemanticStore);

impl SemanticStore {
    pub(super) fn as_shared(&self) -> &SharedSemanticStore {
        &self.0
    }

    pub(super) fn root(&self) -> Option<u64> {
        self.0.root()
    }

    pub(super) fn ingest_from(&mut self, harness: &Harness<Box<dyn AppHandler>>) {
        self.0.ingest_from(harness);
    }

    pub(super) fn ingest(&mut self, surface: &OffscreenSurface) {
        self.0.ingest(surface);
    }

    pub(super) fn resolved_live_nodes(&self) -> Vec<ResolvedNode> {
        self.0.resolved_live_nodes()
    }

    pub(super) fn dump(&self) -> String {
        self.0.dump()
    }

    pub(super) fn has_role(&self, expected: Role) -> bool {
        self.0.has_role(expected)
    }

    pub(super) fn find_entry_center(&self, needle: &str) -> Option<Point<CssPx, Css>> {
        self.0.resolved_live_nodes().into_iter().find_map(|node| {
            if !matches!(node.role, Role::Label | Role::ListItem) {
                return None;
            }
            let matches_label = node
                .label
                .as_deref()
                .is_some_and(|label| label.contains(needle));
            let matches_value = node
                .value
                .as_deref()
                .is_some_and(|value| value.contains(needle));
            if !(matches_label || matches_value) {
                return None;
            }
            let (x0, y0, x1, y1) = node.bounds?;
            if x0 < 220.0 || y0 < 75.0 || x1 <= x0 || y1 <= y0 {
                return None;
            }
            node.center()
        })
    }

    pub(super) fn find_button_center(&self, needle: &str) -> Option<Point<CssPx, Css>> {
        self.0.find_button_center(needle)
    }

    pub(super) fn find_tab_center(
        &self,
        region_label: &str,
        title: &str,
    ) -> Option<Point<CssPx, Css>> {
        self.0.find_tab_center(region_label, title)
    }
}
