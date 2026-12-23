//! Accessibility tree queries for Mail E2E, wrapping `gds::e2e::a11y` with Mail's [`Bounds`].

use gds::e2e::a11y::{ResolvedNode as SharedNode, SemanticStore as SharedSemanticStore};
use zgui::geom::{Css, CssPx, Point};
use zgui::platform::AppHandler;
use zgui::vocab::Role;
use zgui_platform_headless::Harness;

use super::assertions::Bounds;

#[derive(Clone, Debug)]
pub(super) struct ResolvedNode {
    pub(super) id: u64,
    pub(super) role: Role,
    pub(super) label: Option<String>,
    pub(super) value: Option<String>,
    pub(super) bounds: Option<Bounds>,
}

impl ResolvedNode {
    fn from_shared(node: SharedNode) -> Self {
        Self {
            id: node.id,
            role: node.role,
            label: node.label,
            value: node.value,
            bounds: node
                .bounds
                .map(|(x0, y0, x1, y1)| Bounds { x0, y0, x1, y1 }),
        }
    }

    pub(super) fn center(&self) -> Option<Point<CssPx, Css>> {
        let b = self.bounds?;
        (b.width() > 0.0 && b.height() > 0.0)
            .then(|| Point::new(CssPx(b.cx() as f32), CssPx(b.cy() as f32)))
    }
}

#[derive(Default)]
pub(super) struct SemanticStore(SharedSemanticStore);

impl SemanticStore {
    pub(super) fn as_shared(&self) -> &SharedSemanticStore {
        &self.0
    }

    pub(super) fn ingest_from(&mut self, harness: &Harness<Box<dyn AppHandler>>) {
        self.0.ingest_from(harness);
    }

    pub(super) fn resolved_live_nodes(&self) -> Vec<ResolvedNode> {
        self.0
            .resolved_live_nodes()
            .into_iter()
            .map(ResolvedNode::from_shared)
            .collect()
    }

    pub(super) fn dump(&self) -> String {
        self.0.dump()
    }

    pub(super) fn find_exact(&self, role: Option<Role>, exact: &str) -> Option<ResolvedNode> {
        self.0
            .find_exact(role, exact)
            .map(ResolvedNode::from_shared)
    }

    pub(super) fn find_contains(&self, role: Option<Role>, needle: &str) -> Option<ResolvedNode> {
        self.0
            .find_contains(role, needle)
            .map(ResolvedNode::from_shared)
    }

    pub(super) fn buttons_in_band(&self, y_min: f64, y_max: f64) -> Vec<ResolvedNode> {
        self.0
            .buttons_in_band(y_min, y_max)
            .into_iter()
            .map(ResolvedNode::from_shared)
            .collect()
    }

    pub(super) fn interactive_nodes(&self) -> Vec<ResolvedNode> {
        self.0
            .interactive_nodes()
            .into_iter()
            .map(ResolvedNode::from_shared)
            .collect()
    }

    pub(super) fn has_text(&self, needle: &str) -> bool {
        self.0.has_text(needle)
    }

    pub(super) fn count_role_text(&self, role: Role, exact: &str) -> usize {
        self.0.count_role_text(role, exact)
    }

    pub(super) fn footer_anchor(&self, viewport_h: f64) -> Option<Bounds> {
        let min_y = viewport_h - 33.0;
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                matches!(n.role, Role::Status | Role::Button | Role::GenericContainer)
                    && n.label.as_deref().is_some_and(|l| !l.trim().is_empty())
                    && n.bounds.is_some_and(|b| {
                        b.y0 >= min_y && b.height() >= 10.0 && b.height() <= 32.0 && b.width() > 4.0
                    })
            })
            .filter_map(|n| n.bounds)
            .next_back()
    }
}
