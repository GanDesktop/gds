//! Accessibility tree ingestion and world-space geometry queries for Mail E2E.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use zgui::geom::{Css, CssPx, Point};
use zgui::platform::AppHandler;
use zgui::vocab::Role;
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::assertions::Bounds;

struct NodeEntry {
    role: Role,
    label: Option<String>,
    value: Option<String>,
    bounds: Option<(f64, f64, f64, f64)>,
    transform: Option<[f64; 6]>,
    children: Vec<u64>,
    disabled: bool,
}

#[derive(Clone, Debug)]
pub(super) struct ResolvedNode {
    pub(super) id: u64,
    pub(super) depth: usize,
    pub(super) role: Role,
    pub(super) label: Option<String>,
    pub(super) value: Option<String>,
    pub(super) bounds: Option<Bounds>,
    pub(super) disabled: bool,
}

impl ResolvedNode {
    pub(super) fn center(&self) -> Option<Point<CssPx, Css>> {
        let b = self.bounds?;
        (b.width() > 0.0 && b.height() > 0.0)
            .then(|| Point::new(CssPx(b.cx() as f32), CssPx(b.cy() as f32)))
    }
}

const IDENTITY_AFFINE: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn compose_affine(outer: [f64; 6], inner: [f64; 6]) -> [f64; 6] {
    [
        outer[0] * inner[0] + outer[2] * inner[1],
        outer[1] * inner[0] + outer[3] * inner[1],
        outer[0] * inner[2] + outer[2] * inner[3],
        outer[1] * inner[2] + outer[3] * inner[3],
        outer[0] * inner[4] + outer[2] * inner[5] + outer[4],
        outer[1] * inner[4] + outer[3] * inner[5] + outer[5],
    ]
}

fn apply_affine(m: [f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn transform_a11y_rect(m: [f64; 6], r: (f64, f64, f64, f64)) -> Bounds {
    let corners = [
        apply_affine(m, r.0, r.1),
        apply_affine(m, r.2, r.1),
        apply_affine(m, r.2, r.3),
        apply_affine(m, r.0, r.3),
    ];
    let x0 = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let y0 = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let x1 = corners
        .iter()
        .map(|c| c.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = corners
        .iter()
        .map(|c| c.1)
        .fold(f64::NEG_INFINITY, f64::max);
    Bounds { x0, y0, x1, y1 }
}

#[derive(Default)]
pub(super) struct SemanticStore {
    root: Option<u64>,
    focus: Option<u64>,
    nodes: HashMap<u64, NodeEntry>,
}

impl SemanticStore {
    pub(super) fn ingest_from(&mut self, harness: &Harness<Box<dyn AppHandler>>) {
        if let Some(offscreen) = harness.platform().offscreens().first() {
            self.ingest(offscreen);
        }
    }

    pub(super) fn ingest(&mut self, surface: &OffscreenSurface) {
        for update in surface.take_a11y_log() {
            if let Some(tree) = update.tree {
                self.root = Some(tree.root.0);
            }
            self.focus = Some(update.focus.0);
            for (id, node) in update.nodes {
                let bounds = node
                    .bounds()
                    .map(|rect| (rect.x0, rect.y0, rect.x1, rect.y1));
                let transform = node.transform().map(|t| t.as_coeffs());
                let children = node.children().iter().map(|child| child.0).collect();
                self.nodes.insert(
                    id.0,
                    NodeEntry {
                        role: node.role(),
                        label: node.label().map(str::to_owned),
                        value: node.value().map(str::to_owned),
                        bounds,
                        transform,
                        children,
                        disabled: node.is_disabled(),
                    },
                );
            }
        }
    }

    pub(super) fn resolved_live_nodes(&self) -> Vec<ResolvedNode> {
        let mut out = Vec::new();
        let Some(root) = self.root else {
            return out;
        };
        let mut visited = HashSet::new();
        self.collect_live(root, 0, IDENTITY_AFFINE, &mut visited, &mut out);
        out
    }

    fn collect_live(
        &self,
        id: u64,
        depth: usize,
        world: [f64; 6],
        visited: &mut HashSet<u64>,
        out: &mut Vec<ResolvedNode>,
    ) {
        if !visited.insert(id) {
            return;
        }
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let local_to_world = match node.transform {
            Some(t) => compose_affine(world, t),
            None => world,
        };
        let resolved_bounds = node.bounds.map(|b| transform_a11y_rect(local_to_world, b));
        out.push(ResolvedNode {
            id,
            depth,
            role: node.role,
            label: node.label.clone(),
            value: node.value.clone(),
            bounds: resolved_bounds,
            disabled: node.disabled,
        });
        for &child in &node.children {
            self.collect_live(child, depth + 1, local_to_world, visited, out);
        }
    }

    pub(super) fn dump(&self) -> String {
        let live = self.resolved_live_nodes();
        if live.is_empty() {
            return String::from("(empty accessibility tree)\n");
        }
        let mut out = String::new();
        let _ = writeln!(out, "focus={:?}", self.focus);
        for node in live {
            let indent = "  ".repeat(node.depth);
            let _ = write!(out, "{indent}- {:?} (id={})", node.role, node.id);
            if let Some(label) = &node.label {
                let _ = write!(out, " label={label:?}");
            }
            if let Some(value) = &node.value {
                let _ = write!(out, " value={value:?}");
            }
            if let Some(b) = node.bounds {
                let _ = write!(
                    out,
                    " bounds=[{:.1},{:.1},{:.1},{:.1}] ({:.1}x{:.1})",
                    b.x0,
                    b.y0,
                    b.x1,
                    b.y1,
                    b.width(),
                    b.height()
                );
            }
            if node.disabled {
                let _ = write!(out, " [disabled]");
            }
            let _ = writeln!(out);
        }
        out
    }

    pub(super) fn find_exact(&self, role: Option<Role>, exact: &str) -> Option<ResolvedNode> {
        self.resolved_live_nodes().into_iter().find(|n| {
            role.is_none_or(|r| n.role == r)
                && n.label.as_deref() == Some(exact)
                && n.bounds
                    .is_some_and(|b| b.width() > 0.5 && b.height() > 0.5)
        })
    }

    pub(super) fn find_contains(&self, role: Option<Role>, needle: &str) -> Option<ResolvedNode> {
        self.resolved_live_nodes().into_iter().find(|n| {
            role.is_none_or(|r| n.role == r)
                && (n.label.as_deref().is_some_and(|l| l.contains(needle))
                    || n.value.as_deref().is_some_and(|v| v.contains(needle)))
                && n.bounds
                    .is_some_and(|b| b.width() > 0.5 && b.height() > 0.5)
        })
    }

    #[allow(dead_code)]
    pub(super) fn find_all_contains(&self, role: Option<Role>, needle: &str) -> Vec<ResolvedNode> {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                role.is_none_or(|r| n.role == r)
                    && (n.label.as_deref().is_some_and(|l| l.contains(needle))
                        || n.value.as_deref().is_some_and(|v| v.contains(needle)))
                    && n.bounds
                        .is_some_and(|b| b.width() > 0.5 && b.height() > 0.5)
            })
            .collect()
    }

    pub(super) fn buttons_in_band(&self, y_min: f64, y_max: f64) -> Vec<ResolvedNode> {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                matches!(
                    n.role,
                    Role::Button | Role::Tab | Role::Switch | Role::MenuItem
                ) && n.bounds.is_some_and(|b| {
                    b.width() > 1.0 && b.height() > 1.0 && b.cy() >= y_min && b.cy() <= y_max
                })
            })
            .collect()
    }

    pub(super) fn interactive_nodes(&self) -> Vec<ResolvedNode> {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                matches!(
                    n.role,
                    Role::Button
                        | Role::Tab
                        | Role::Switch
                        | Role::TextInput
                        | Role::Search
                        | Role::ComboBox
                        | Role::CheckBox
                ) && n
                    .bounds
                    .is_some_and(|b| b.width() > 1.0 && b.height() > 1.0)
            })
            .collect()
    }

    pub(super) fn has_text(&self, needle: &str) -> bool {
        self.find_contains(None, needle).is_some()
    }

    pub(super) fn count_role_text(&self, role: Role, exact: &str) -> usize {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                n.role == role
                    && n.label.as_deref() == Some(exact)
                    && n.bounds
                        .is_some_and(|b| b.width() > 0.5 && b.height() > 0.5)
            })
            .count()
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
