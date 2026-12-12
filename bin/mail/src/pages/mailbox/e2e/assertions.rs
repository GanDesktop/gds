//! Automated geometry alignment, zero-shock (layout stability), overlap/clipping,
//! and animation smoothness assertions for Mail E2E.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct Bounds {
    pub(super) x0: f64,
    pub(super) y0: f64,
    pub(super) x1: f64,
    pub(super) y1: f64,
}

impl Bounds {
    pub(super) fn width(self) -> f64 {
        (self.x1 - self.x0).max(0.0)
    }

    pub(super) fn height(self) -> f64 {
        (self.y1 - self.y0).max(0.0)
    }

    pub(super) fn cx(self) -> f64 {
        (self.x0 + self.x1) * 0.5
    }

    pub(super) fn cy(self) -> f64 {
        (self.y0 + self.y1) * 0.5
    }

    pub(super) fn intersects(self, other: Self, inset: f64) -> bool {
        (self.x0 + inset) < (other.x1 - inset)
            && (other.x0 + inset) < (self.x1 - inset)
            && (self.y0 + inset) < (other.y1 - inset)
            && (other.y0 + inset) < (self.y1 - inset)
    }
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct CheckOutcome {
    pub(super) category: &'static str,
    pub(super) name: String,
    pub(super) passed: bool,
    pub(super) detail: String,
}

#[derive(Default, Serialize)]
pub(super) struct GeometryReport {
    pub(super) checks: Vec<CheckOutcome>,
}

impl GeometryReport {
    pub(super) fn record(
        &mut self,
        category: &'static str,
        name: impl Into<String>,
        passed: bool,
        detail: impl Into<String>,
    ) {
        let name = name.into();
        let detail = detail.into();
        let tag = if passed { "PASS" } else { "FAIL" };
        eprintln!("[mail-e2e][{tag}][{category}] {name}: {detail}");
        self.checks.push(CheckOutcome {
            category,
            name,
            passed,
            detail,
        });
    }

    /// Asserts that all controls in a horizontal row align in vertical center and height.
    pub(super) fn check_row_aligned(
        &mut self,
        name: &str,
        items: &[(String, Bounds)],
        height_tol: f64,
        center_tol: f64,
    ) {
        if items.len() < 2 {
            self.record(
                "alignment",
                name,
                false,
                format!("expected >=2 row items, found {}", items.len()),
            );
            return;
        }
        let min_h = items
            .iter()
            .map(|(_, b)| b.height())
            .fold(f64::INFINITY, f64::min);
        let max_h = items
            .iter()
            .map(|(_, b)| b.height())
            .fold(f64::NEG_INFINITY, f64::max);
        let min_cy = items
            .iter()
            .map(|(_, b)| b.cy())
            .fold(f64::INFINITY, f64::min);
        let max_cy = items
            .iter()
            .map(|(_, b)| b.cy())
            .fold(f64::NEG_INFINITY, f64::max);
        let dh = max_h - min_h;
        let dcy = max_cy - min_cy;
        let passed = dh <= height_tol && dcy <= center_tol;
        let summary: Vec<String> = items
            .iter()
            .map(|(l, b)| format!("{l}(h={:.1},cy={:.1})", b.height(), b.cy()))
            .collect();
        self.record(
            "alignment",
            name,
            passed,
            format!(
                "Δh={dh:.1}px (tol={height_tol:.1}), Δcy={dcy:.1}px (tol={center_tol:.1}) | {}",
                summary.join(", ")
            ),
        );
    }

    /// Asserts that items in a vertical column share the same left x-rail.
    pub(super) fn check_column_aligned(
        &mut self,
        name: &str,
        items: &[(String, Bounds)],
        x_tol: f64,
    ) {
        if items.len() < 2 {
            self.record(
                "alignment",
                name,
                false,
                format!("expected >=2 column items, found {}", items.len()),
            );
            return;
        }
        let min_x = items
            .iter()
            .map(|(_, b)| b.x0)
            .fold(f64::INFINITY, f64::min);
        let max_x = items
            .iter()
            .map(|(_, b)| b.x0)
            .fold(f64::NEG_INFINITY, f64::max);
        let dx = max_x - min_x;
        let passed = dx <= x_tol;
        let summary: Vec<String> = items
            .iter()
            .map(|(l, b)| format!("{l}(x0={:.1})", b.x0))
            .collect();
        self.record(
            "alignment",
            name,
            passed,
            format!("Δx0={dx:.1}px (tol={x_tol:.1}) | {}", summary.join(", ")),
        );
    }

    /// Asserts that a stable anchor element did not jump across an interaction.
    pub(super) fn check_no_shock(
        &mut self,
        name: &str,
        before: Option<Bounds>,
        after: Option<Bounds>,
        tol_x: f64,
        tol_y: f64,
    ) {
        let (Some(b), Some(a)) = (before, after) else {
            self.record(
                "no-shock",
                name,
                false,
                format!("missing anchor bounds: before={before:?}, after={after:?}"),
            );
            return;
        };
        let dx = (a.x0 - b.x0).abs();
        let dy = (a.y0 - b.y0).abs();
        let dw = (a.width() - b.width()).abs();
        let dh = (a.height() - b.height()).abs();
        let passed = dx <= tol_x && dy <= tol_y;
        self.record(
            "no-shock",
            name,
            passed,
            format!(
                "Δx={dx:.1}px (tol={tol_x:.1}), Δy={dy:.1}px (tol={tol_y:.1}), Δw={dw:.1}px, Δh={dh:.1}px | before=[{:.1},{:.1},{:.1},{:.1}] after=[{:.1},{:.1},{:.1},{:.1}]",
                b.x0, b.y0, b.x1, b.y1, a.x0, a.y0, a.x1, a.y1
            ),
        );
    }

    /// Asserts that two horizontal edges (e.g., split-pane headers) align on the same Y coordinate.
    pub(super) fn check_y_aligned(
        &mut self,
        name: &str,
        left_label: &str,
        left_y: f64,
        right_label: &str,
        right_y: f64,
        tol: f64,
    ) {
        let dy = (left_y - right_y).abs();
        let passed = dy <= tol;
        self.record(
            "alignment",
            name,
            passed,
            format!(
                "Δy={dy:.1}px (tol={tol:.1}) | {left_label}={left_y:.1}, {right_label}={right_y:.1}"
            ),
        );
    }

    /// Asserts that controls neither overlap each other nor clip outside the viewport.
    /// When `check_vertical_bounds` is false (scrollable pages), checks horizontal bounds + overlap.
    pub(super) fn check_no_overlap_or_clip(
        &mut self,
        name: &str,
        viewport_w: f64,
        viewport_h: f64,
        items: &[(String, Bounds)],
    ) {
        self.check_bounds_inner(name, viewport_w, Some(viewport_h), items);
    }

    /// Asserts no overlap and no horizontal clipping on vertically scrollable pages.
    pub(super) fn check_no_overlap_or_horizontal_clip(
        &mut self,
        name: &str,
        viewport_w: f64,
        items: &[(String, Bounds)],
    ) {
        self.check_bounds_inner(name, viewport_w, None, items);
    }

    fn check_bounds_inner(
        &mut self,
        name: &str,
        viewport_w: f64,
        viewport_h: Option<f64>,
        items: &[(String, Bounds)],
    ) {
        let mut issues = Vec::new();
        for (label, b) in items {
            let horiz_clip = b.x0 < -1.0 || b.x1 > viewport_w + 1.0;
            let vert_clip = viewport_h.is_some_and(|vh| b.y0 < -1.0 || b.y1 > vh + 1.0);
            if horiz_clip || vert_clip {
                issues.push(format!(
                    "clipped:{label}[{:.1},{:.1},{:.1},{:.1}]",
                    b.x0, b.y0, b.x1, b.y1
                ));
            }
        }
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                if items[i].1.intersects(items[j].1, 1.5) {
                    // Ignore container-child nesting where one fully encloses the other.
                    let a = items[i].1;
                    let b = items[j].1;
                    let nested = (a.x0 <= b.x0 + 1.0
                        && a.y0 <= b.y0 + 1.0
                        && a.x1 >= b.x1 - 1.0
                        && a.y1 >= b.y1 - 1.0)
                        || (b.x0 <= a.x0 + 1.0
                            && b.y0 <= a.y0 + 1.0
                            && b.x1 >= a.x1 - 1.0
                            && b.y1 >= a.y1 - 1.0);
                    if !nested {
                        issues.push(format!("overlap:{} <-> {}", items[i].0, items[j].0));
                    }
                }
            }
        }
        let passed = issues.is_empty();
        let scope = match viewport_h {
            Some(vh) => format!("{viewport_w:.0}x{vh:.0}"),
            None => format!("w={viewport_w:.0} (scrollable)"),
        };
        self.record(
            "bounds",
            name,
            passed,
            if passed {
                format!("{} controls clean within {scope}", items.len())
            } else {
                issues.join("; ")
            },
        );
    }

    /// Asserts that an animated metric moves smoothly through >=2 intermediate states monotonically.
    pub(super) fn check_animation_smooth(&mut self, name: &str, samples: &[f64]) {
        if samples.len() < 4 {
            self.record(
                "animation",
                name,
                false,
                format!("too few samples: {samples:?}"),
            );
            return;
        }
        let start = samples[0];
        let end = *samples.last().unwrap_or(&start);
        let span = (end - start).abs();
        let dir = (end - start).signum();
        let mut intermediates = 0usize;
        let mut reversals = 0usize;
        for w in samples.windows(2) {
            let delta = w[1] - w[0];
            if delta.abs() > 0.25 && delta.signum() != dir {
                reversals += 1;
            }
        }
        for &v in &samples[1..samples.len() - 1] {
            let frac = if span > 0.0 {
                (v - start).abs() / span
            } else {
                0.0
            };
            if frac > 0.05 && frac < 0.95 {
                intermediates += 1;
            }
        }
        let passed = span > 8.0 && intermediates >= 2 && reversals == 0;
        self.record(
            "animation",
            name,
            passed,
            format!(
                "start={start:.1} -> end={end:.1} (span={span:.1}px), intermediates={intermediates}, reversals={reversals}, samples={:?}",
                samples
                    .iter()
                    .map(|v| (v * 10.0).round() / 10.0)
                    .collect::<Vec<_>>()
            ),
        );
    }

    pub(super) fn write_and_finalize(&self, artifacts: &Path, strict: bool) -> Result<()> {
        let report_path = artifacts.join("geometry-report.json");
        let encoded = serde_json::to_string_pretty(self)?;
        fs::write(&report_path, encoded)
            .with_context(|| format!("write geometry report {}", report_path.display()))?;
        let total = self.checks.len();
        let failed: Vec<&CheckOutcome> = self.checks.iter().filter(|c| !c.passed).collect();
        eprintln!(
            "[mail-e2e] Summary: {}/{} checks passed ({} failed). Report: {}",
            total - failed.len(),
            total,
            failed.len(),
            report_path.display()
        );
        if strict && !failed.is_empty() {
            let mut summary = String::new();
            for item in &failed {
                summary.push_str(&format!(
                    "\n  - [{}] {}: {}",
                    item.category, item.name, item.detail
                ));
            }
            bail!(
                "{} Mail E2E checks failed (see {}):{summary}",
                failed.len(),
                report_path.display()
            );
        }
        Ok(())
    }
}
