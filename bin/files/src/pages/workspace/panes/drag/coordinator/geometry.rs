//! Drag geometry helpers, CSS bounding boxes, and sidebar insertion-gap resolution.

use zgui::prelude::NodeRef;

pub(in super::super) const QUICK_ACCESS_ZONE_KEY: &str = "quick-access-zone";
pub(in super::super) const TAB_GAP_EDGE_BAND: f32 = 7.0;
pub(in super::super) const QUICK_ACCESS_GAP_EDGE_BAND: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum SidebarGapSection {
    Tabs,
    QuickAccess,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum GapIndicator {
    Line { left: f32, top: f32, width: f32 },
    Section,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct SidebarGapTarget {
    pub(in super::super) section: SidebarGapSection,
    pub(in super::super) index: usize,
    pub(in super::super) indicator: GapIndicator,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct CssRect {
    pub(in super::super) left: f32,
    pub(in super::super) top: f32,
    pub(in super::super) width: f32,
    pub(in super::super) height: f32,
}

impl CssRect {
    pub(in super::super) fn from_node(node: &NodeRef) -> Option<Self> {
        let bounds = node.window_bounds()?;
        let scale = node.scale().max(0.01);
        let width = bounds.size.width.0 / scale;
        let height = bounds.size.height.0 / scale;
        if width <= 0.5 || height <= 0.5 {
            return None;
        }
        Some(Self {
            left: bounds.origin.x.0 / scale,
            top: bounds.origin.y.0 / scale,
            width,
            height,
        })
    }

    pub(in super::super) fn right(self) -> f32 {
        self.left + self.width
    }

    pub(in super::super) fn bottom(self) -> f32 {
        self.top + self.height
    }

    pub(in super::super) fn contains(self, pos: (f32, f32)) -> bool {
        pos.0 >= self.left && pos.0 <= self.right() && pos.1 >= self.top && pos.1 <= self.bottom()
    }
}

pub(in super::super) fn resolve_list_gap(
    section: SidebarGapSection,
    container: CssRect,
    rows: &[CssRect],
    pos: (f32, f32),
    edge_band: f32,
    min_index: usize,
) -> Option<SidebarGapTarget> {
    if !container.contains(pos) {
        return None;
    }
    if rows.is_empty() {
        return Some(SidebarGapTarget {
            section,
            index: min_index,
            indicator: GapIndicator::Section,
        });
    }
    let count = rows.len();
    let y = pos.1;
    let raw_slot = if y < rows[0].top {
        0
    } else {
        let mut found = None;
        for (idx, row) in rows.iter().enumerate() {
            if y <= row.bottom() {
                if y < row.top {
                    found = Some(idx);
                } else {
                    let band = edge_band.min(row.height * 0.25);
                    if band > 0.0 && y < row.top + band && idx >= min_index {
                        found = Some(idx);
                    } else if band > 0.0 && y > row.bottom() - band && idx + 1 >= min_index {
                        found = Some(idx + 1);
                    } else {
                        return None;
                    }
                }
                break;
            }
        }
        found.unwrap_or(count)
    };
    let index = raw_slot.clamp(min_index, count);
    let anchor = rows[index.min(count - 1)];
    let left = anchor.left.max(container.left);
    let right = anchor.right().min(container.right());
    let width = (right - left).max(0.0);
    let raw_top = if index == 0 {
        rows[0].top - 2.0
    } else if index < count {
        (rows[index - 1].bottom() + rows[index].top) * 0.5 - 1.0
    } else {
        rows[count - 1].bottom() + 1.0
    };
    let max_top = (container.bottom() - 2.0).max(container.top);
    let top = raw_top.clamp(container.top, max_top);
    Some(SidebarGapTarget {
        section,
        index,
        indicator: GapIndicator::Line { left, top, width },
    })
}

pub(super) fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}
