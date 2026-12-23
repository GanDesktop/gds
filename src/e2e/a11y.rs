//! Accessibility tree ingestion, world-space geometry resolution, and semantic queries for
//! headless `zgui` E2E runs.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use zgui::geom::{Css, CssPx, Point};
use zgui::platform::AppHandler;
use zgui::vocab::Role;
use zgui_platform_headless::{Harness, OffscreenSurface};

struct NodeEntry {
    role: Role,
    label: Option<String>,
    value: Option<String>,
    bounds: Option<(f64, f64, f64, f64)>,
    transform: Option<[f64; 6]>,
    children: Vec<u64>,
    disabled: bool,
}

/// Live accessibility node with its bounding box resolved into window/world coordinates.
#[derive(Clone, Debug)]
pub struct ResolvedNode {
    pub id: u64,
    pub depth: usize,
    pub role: Role,
    pub label: Option<String>,
    pub value: Option<String>,
    pub bounds: Option<(f64, f64, f64, f64)>,
    pub disabled: bool,
}

impl ResolvedNode {
    /// Returns the center point of this node's resolved bounds when width and height are positive.
    #[must_use]
    pub fn center(&self) -> Option<Point<CssPx, Css>> {
        let (x0, y0, x1, y1) = self.bounds?;
        (x1 > x0 && y1 > y0).then(|| {
            Point::new(
                CssPx(((x0 + x1) * 0.5) as f32),
                CssPx(((y0 + y1) * 0.5) as f32),
            )
        })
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

fn transform_a11y_rect(m: [f64; 6], r: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let corners = [
        apply_affine(m, r.0, r.1),
        apply_affine(m, r.2, r.1),
        apply_affine(m, r.2, r.3),
        apply_affine(m, r.0, r.3),
    ];
    let min_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let min_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let max_x = corners
        .iter()
        .map(|c| c.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = corners
        .iter()
        .map(|c| c.1)
        .fold(f64::NEG_INFINITY, f64::max);
    (min_x, min_y, max_x, max_y)
}

fn bounds_exceed(bounds: Option<(f64, f64, f64, f64)>, min_extent: f64) -> bool {
    bounds.is_some_and(|(x0, y0, x1, y1)| (x1 - x0) > min_extent && (y1 - y0) > min_extent)
}

/// Incremental mirror of the headless accessibility tree emitted by an [`OffscreenSurface`].
#[derive(Default)]
pub struct SemanticStore {
    root: Option<u64>,
    focus: Option<u64>,
    nodes: HashMap<u64, NodeEntry>,
}

impl SemanticStore {
    /// Returns the current accessibility tree root node ID, if initialized.
    #[must_use]
    pub fn root(&self) -> Option<u64> {
        self.root
    }

    /// Returns the currently focused accessibility node ID, if known.
    #[must_use]
    pub fn focus(&self) -> Option<u64> {
        self.focus
    }

    /// Drains pending accessibility updates from the primary offscreen surface of `harness`.
    pub fn ingest_from(&mut self, harness: &Harness<Box<dyn AppHandler>>) {
        if let Some(offscreen) = harness.platform().offscreens().first() {
            self.ingest(offscreen);
        }
    }

    /// Drains pending accessibility updates from a specific offscreen `surface`.
    pub fn ingest(&mut self, surface: &OffscreenSurface) {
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

    /// Walks live nodes reachable from `root` in pre-order, composing transforms into world bounds.
    #[must_use]
    pub fn resolved_live_nodes(&self) -> Vec<ResolvedNode> {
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

    /// Formats the live accessibility tree into a human-readable diagnostic snapshot.
    #[must_use]
    pub fn dump(&self) -> String {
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
            if let Some((x0, y0, x1, y1)) = node.bounds {
                let w = (x1 - x0).max(0.0);
                let h = (y1 - y0).max(0.0);
                let _ = write!(
                    out,
                    " bounds=[{x0:.1},{y0:.1},{x1:.1},{y1:.1}] ({w:.1}x{h:.1})"
                );
            }
            if node.disabled {
                let _ = write!(out, " [disabled]");
            }
            let _ = writeln!(out);
        }
        out
    }

    /// Returns whether any live node currently has `expected` role.
    #[must_use]
    pub fn has_role(&self, expected: Role) -> bool {
        self.resolved_live_nodes()
            .into_iter()
            .any(|node| node.role == expected)
    }

    /// Finds the center of the first visible `Button` or `Tab` whose label contains `needle`.
    #[must_use]
    pub fn find_button_center(&self, needle: &str) -> Option<Point<CssPx, Css>> {
        self.resolved_live_nodes().into_iter().find_map(|node| {
            if !matches!(node.role, Role::Button | Role::Tab) {
                return None;
            }
            if !node
                .label
                .as_deref()
                .is_some_and(|label| label.contains(needle))
            {
                return None;
            }
            node.center()
        })
    }

    /// Finds the center of a button titled `title` nested inside a region labeled `region_label`.
    #[must_use]
    pub fn find_tab_center(&self, region_label: &str, title: &str) -> Option<Point<CssPx, Css>> {
        let nodes = self.resolved_live_nodes();
        nodes.iter().enumerate().find_map(|(index, region)| {
            if region.label.as_deref() != Some(region_label) {
                return None;
            }
            let tab = nodes[index + 1..]
                .iter()
                .take_while(|node| node.depth > region.depth)
                .find(|node| node.role == Role::Button && node.label.as_deref() == Some(title))?;
            tab.center()
        })
    }

    /// Finds the first visible node matching `role` (when given) and exact `label`.
    #[must_use]
    pub fn find_exact(&self, role: Option<Role>, exact: &str) -> Option<ResolvedNode> {
        self.resolved_live_nodes().into_iter().find(|n| {
            role.is_none_or(|r| n.role == r)
                && n.label.as_deref() == Some(exact)
                && bounds_exceed(n.bounds, 0.5)
        })
    }

    /// Finds the first visible node matching `role` (when given) whose label or value contains
    /// `needle`.
    #[must_use]
    pub fn find_contains(&self, role: Option<Role>, needle: &str) -> Option<ResolvedNode> {
        self.resolved_live_nodes().into_iter().find(|n| {
            role.is_none_or(|r| n.role == r)
                && (n.label.as_deref().is_some_and(|l| l.contains(needle))
                    || n.value.as_deref().is_some_and(|v| v.contains(needle)))
                && bounds_exceed(n.bounds, 0.5)
        })
    }

    /// Finds all visible nodes matching `role` (when given) whose label or value contains `needle`.
    #[must_use]
    pub fn find_all_contains(&self, role: Option<Role>, needle: &str) -> Vec<ResolvedNode> {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                role.is_none_or(|r| n.role == r)
                    && (n.label.as_deref().is_some_and(|l| l.contains(needle))
                        || n.value.as_deref().is_some_and(|v| v.contains(needle)))
                    && bounds_exceed(n.bounds, 0.5)
            })
            .collect()
    }

    /// Returns visible action controls (`Button`, `Tab`, `Switch`, `MenuItem`) whose vertical
    /// center lies within `[y_min, y_max]`.
    #[must_use]
    pub fn buttons_in_band(&self, y_min: f64, y_max: f64) -> Vec<ResolvedNode> {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                matches!(
                    n.role,
                    Role::Button | Role::Tab | Role::Switch | Role::MenuItem
                ) && n.bounds.is_some_and(|(x0, y0, x1, y1)| {
                    let cy = (y0 + y1) * 0.5;
                    (x1 - x0) > 1.0 && (y1 - y0) > 1.0 && cy >= y_min && cy <= y_max
                })
            })
            .collect()
    }

    /// Returns all visible interactive controls in the live tree.
    #[must_use]
    pub fn interactive_nodes(&self) -> Vec<ResolvedNode> {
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
                ) && bounds_exceed(n.bounds, 1.0)
            })
            .collect()
    }

    /// Returns whether any visible node's label or value contains `needle`.
    #[must_use]
    pub fn has_text(&self, needle: &str) -> bool {
        self.find_contains(None, needle).is_some()
    }

    /// Counts visible nodes with the given `role` and exact `label`.
    #[must_use]
    pub fn count_role_text(&self, role: Role, exact: &str) -> usize {
        self.resolved_live_nodes()
            .into_iter()
            .filter(|n| {
                n.role == role && n.label.as_deref() == Some(exact) && bounds_exceed(n.bounds, 0.5)
            })
            .count()
    }
}
