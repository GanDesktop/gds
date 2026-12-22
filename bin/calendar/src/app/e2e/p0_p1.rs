//! Additional P0/P1 visual E2E captures: Command Palette, Big Year planner, Tasks Dock,
//! and open DatePicker / Year dropdown / TimePicker popups.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use zgui::geom::{CssPx, Point};
use zgui::platform::{AppHandler, SurfaceEvent};
use zgui::prelude::*;
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Timestamp,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::{Session, clear_toasts, pump_frames};
use crate::{
    entities::{TodoStatus, YearDisplayMode},
    features::workspace_state::{CalendarView, DEMO_TODAY, RightPaneTab},
};

struct NodeSnap {
    role: String,
    label: Option<String>,
    value: Option<String>,
    bounds: Option<(f64, f64, f64, f64)>,
    translate: (f64, f64),
    children: Vec<String>,
}

struct A11yTree {
    nodes: HashMap<String, NodeSnap>,
    root: Option<String>,
}

impl A11yTree {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            root: None,
        }
    }

    fn sync(&mut self, offscreen: &OffscreenSurface) {
        for update in offscreen.take_a11y_log() {
            if let Some(tree) = update.tree {
                self.root = Some(format!("{:?}", tree.root));
            }
            for (id, node) in update.nodes {
                let translate = match node.transform() {
                    Some(affine) => {
                        let c = affine.as_coeffs();
                        (c[4], c[5])
                    }
                    None => (0.0, 0.0),
                };
                self.nodes.insert(
                    format!("{id:?}"),
                    NodeSnap {
                        role: format!("{:?}", node.role()),
                        label: node.label().map(str::to_owned),
                        value: node.value().map(str::to_owned),
                        bounds: node.bounds().map(|b| (b.x0, b.y0, b.x1, b.y1)),
                        translate,
                        children: node.children().iter().map(|c| format!("{c:?}")).collect(),
                    },
                );
            }
        }
    }

    fn live_ids(&self) -> HashSet<String> {
        let mut visited = HashSet::new();
        let Some(root_id) = &self.root else {
            return visited;
        };
        let mut stack = vec![root_id.clone()];
        while let Some(id) = stack.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            if let Some(node) = self.nodes.get(&id) {
                for child in &node.children {
                    stack.push(child.clone());
                }
            }
        }
        visited
    }

    fn window_rects(&self) -> HashMap<String, (f32, f32, f32, f32)> {
        let mut rects = HashMap::new();
        let Some(root_id) = &self.root else {
            return rects;
        };
        let Some(root_node) = self.nodes.get(root_id) else {
            return rects;
        };
        let mut stack: Vec<_> = root_node
            .children
            .iter()
            .map(|c| (c.clone(), (0.0_f64, 0.0_f64)))
            .collect();
        while let Some((id, (ox, oy))) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            let (nx, ny) = (ox + node.translate.0, oy + node.translate.1);
            if let Some((x0, y0, x1, y1)) = node.bounds {
                rects.insert(
                    id,
                    (
                        (nx + x0) as f32,
                        (ny + y0) as f32,
                        (nx + x1) as f32,
                        (ny + y1) as f32,
                    ),
                );
            }
            for child in &node.children {
                stack.push((child.clone(), (nx, ny)));
            }
        }
        rects
    }

    fn find_combobox_rect(
        &self,
        label: &str,
        value_pred: impl Fn(&str) -> bool,
    ) -> Option<(f32, f32, f32, f32)> {
        let live = self.live_ids();
        let rects = self.window_rects();
        let (id, _) = self.nodes.iter().find(|(id, node)| {
            live.contains(*id)
                && node.role == "ComboBox"
                && node.label.as_deref() == Some(label)
                && node.value.as_deref().is_some_and(&value_pred)
        })?;
        rects.get(id).copied()
    }

    fn find_button_rect(&self, label: &str) -> Option<(f32, f32, f32, f32)> {
        let live = self.live_ids();
        let rects = self.window_rects();
        let (id, _) = self.nodes.iter().find(|(id, node)| {
            live.contains(*id) && node.role == "Button" && node.label.as_deref() == Some(label)
        })?;
        rects.get(id).copied()
    }

    fn has_option(&self, pred: impl Fn(&str) -> bool) -> bool {
        let live = self.live_ids();
        self.nodes.iter().any(|(id, node)| {
            live.contains(id)
                && node.role == "ListBoxOption"
                && node.label.as_deref().is_some_and(&pred)
        })
    }
}

fn click_rect_center(
    harness: &mut Harness<Box<dyn AppHandler>>,
    (x0, y0, x1, y1): (f32, f32, f32, f32),
) {
    let pt = Point::new(CssPx((x0 + x1) * 0.5), CssPx((y0 + y1) * 0.5));
    for action in [PointerAction::Pressed, PointerAction::Released] {
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action,
            event: PointerEvent::mouse(pt).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
    }
    pump_frames(harness);
}

fn press_escape(harness: &mut Harness<Box<dyn AppHandler>>) {
    for state in [KeyState::Pressed, KeyState::Released] {
        harness.deliver_to_first(SurfaceEvent::Key {
            state,
            event: KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
    }
    pump_frames(harness);
}

pub(super) fn capture_p0_p1(ctx: &mut Session<'_>, out_dir: &Path) -> Result<()> {
    // 25. Command Palette (Ctrl+K)
    ctx.controller.subpage.set(None);
    ctx.controller.set_view(CalendarView::Week);
    clear_toasts(ctx.harness);
    ctx.controller.toggle_command_palette();
    ensure!(
        !ctx.controller.search_palette_items("sync").is_empty(),
        "Command palette search for \"sync\" must return matches"
    );
    ctx.capture("25-command-palette-dark-wide", out_dir)?;
    ctx.controller.toggle_command_palette();
    pump_frames(ctx.harness);

    // 26. Big Year continuous 12-row wall planner
    ctx.controller.set_view(CalendarView::Year);
    ctx.controller.year_mode.set(YearDisplayMode::BigYear);
    ctx.capture("26-big-year-dark-wide", out_dir)?;
    ctx.controller.year_mode.set(YearDisplayMode::Heatmap);

    // 27. Unified Right Side Pane (Tasks tab) + time-block scheduling
    ctx.controller.set_view(CalendarView::Week);
    ctx.controller.select_date(DEMO_TODAY);
    ctx.controller.open_right_pane(RightPaneTab::Tasks);
    let todos = ctx.controller.todos.get_untracked();
    if let Some(open_todo) = todos
        .iter()
        .find(|t| !matches!(t.status, TodoStatus::Completed | TodoStatus::Cancelled))
    {
        let before = ctx.controller.snapshot_store().events().len();
        ensure!(
            ctx.controller
                .schedule_todo_time_block(&open_todo.uid, Some(DEMO_TODAY), 60),
            "schedule_todo_time_block must succeed for an open VTODO"
        );
        let after = ctx.controller.snapshot_store().events().len();
        ensure!(
            after > before,
            "schedule_todo_time_block must create a new timed event in CalendarStore"
        );
    }
    ctx.controller.set_view(CalendarView::Week);
    ctx.controller.select_date(DEMO_TODAY);
    ctx.controller.open_right_pane(RightPaneTab::Tasks);
    clear_toasts(ctx.harness);
    ctx.capture("27-tasks-dock-dark-wide", out_dir)?;
    ctx.controller.close_right_pane();
    pump_frames(ctx.harness);

    // 28. Collapsed sidebar (zero-shift icon rail)
    ctx.controller.set_view(CalendarView::Week);
    ctx.controller
        .prefs
        .edit(|p| p.sidebar_collapsed = Some(true));
    clear_toasts(ctx.harness);
    ctx.capture("28-sidebar-collapsed-dark-wide", out_dir)?;
    ctx.controller.prefs.edit(|p| p.sidebar_collapsed = None);
    pump_frames(ctx.harness);

    // 29. View-aware Go-to-Month modal
    ctx.controller.set_view(CalendarView::Month);
    clear_toasts(ctx.harness);
    ctx.controller.open_go_to_date();
    ctx.capture("29-goto-month-modal-dark-wide", out_dir)?;
    ctx.controller.go_to_date_open.set(false);
    pump_frames(ctx.harness);

    // 31-34. A11y-driven popup captures + Week header alignment & day-click check
    let offscreen = ctx
        .harness
        .platform()
        .offscreens()
        .first()
        .cloned()
        .context("expected headless offscreen surface")?;
    offscreen.set_a11y_listener(true);
    let mut tree = A11yTree::new();
    let res = (|| -> Result<()> {
        capture_picker_popups(ctx, &offscreen, &mut tree, out_dir)?;
        capture_week_rpane_aligned(ctx, &offscreen, &mut tree, out_dir)?;
        Ok(())
    })();
    offscreen.set_a11y_listener(false);
    res
}

fn capture_week_rpane_aligned(
    ctx: &mut Session<'_>,
    offscreen: &OffscreenSurface,
    tree: &mut A11yTree,
    out_dir: &Path,
) -> Result<()> {
    ctx.controller.subpage.set(None);
    ctx.controller.set_view(CalendarView::Week);
    ctx.controller
        .prefs
        .edit(|p| p.show_secondary_tz_gutter = true);
    ctx.controller.select_day_overview(DEMO_TODAY);
    clear_toasts(ctx.harness);
    ctx.capture("34-week-rpane-aligned-dark-wide", out_dir)?;

    tree.sync(offscreen);
    let target_day =
        chrono::NaiveDate::from_ymd_opt(2026, 12, 10).context("valid target day 2026-12-10")?;
    let target_label = crate::shared::time::format_date_full(target_day);
    let day_head_rect = tree
        .find_button_rect(&target_label)
        .with_context(|| format!("Week header button '{target_label}' not found"))?;
    click_rect_center(ctx.harness, day_head_rect);

    ensure!(
        ctx.controller.view.get_untracked() == CalendarView::Week,
        "Clicking Week day header must keep view on Week"
    );
    ensure!(
        ctx.controller.selected_date.get_untracked() == target_day,
        "Clicking Week day header must update selected_date to {target_day}"
    );
    ensure!(
        ctx.controller.prefs.snapshot().inspector_open
            && ctx.controller.right_pane_tab.get_untracked() == RightPaneTab::Details,
        "Clicking Week day header must keep RightSidePane open on Details"
    );

    ctx.controller
        .prefs
        .edit(|p| p.show_secondary_tz_gutter = false);
    ctx.controller.close_right_pane();
    pump_frames(ctx.harness);
    Ok(())
}

fn capture_picker_popups(
    ctx: &mut Session<'_>,
    offscreen: &OffscreenSurface,
    tree: &mut A11yTree,
    out_dir: &Path,
) -> Result<()> {
    ctx.controller.set_view(CalendarView::Week);
    ctx.controller.open_create_at(DEMO_TODAY, 14);
    clear_toasts(ctx.harness);
    pump_frames(ctx.harness);

    tree.sync(offscreen);

    let start_date_rect = tree
        .find_combobox_rect("Start", |v| !v.contains(':'))
        .context("Start Date ComboBox bounds not found in Create Event modal")?;
    click_rect_center(ctx.harness, start_date_rect);
    tree.sync(offscreen);
    ensure!(
        tree.find_button_rect("Choose year (2026)").is_some(),
        "DatePickerPopup must expose 'Choose year (2026)' trigger"
    );
    ctx.capture("31-datepicker-open-dark-wide", out_dir)?;

    let year_btn_rect = tree
        .find_button_rect("Choose year (2026)")
        .context("Year dropdown trigger bounds not found")?;
    click_rect_center(ctx.harness, year_btn_rect);
    tree.sync(offscreen);
    ensure!(
        tree.has_option(|label| label == "2026"),
        "Year dropdown menu must contain option '2026'"
    );
    ctx.capture("32-datepicker-year-dropdown-dark-wide", out_dir)?;

    // First Escape closes only the Year dropdown; second closes the DatePicker popup.
    press_escape(ctx.harness);
    tree.sync(offscreen);
    ensure!(
        !tree.has_option(|label| label == "2026")
            && tree.find_button_rect("Choose year (2026)").is_some(),
        "First Escape must close only the Year dropdown while keeping DatePicker open"
    );
    press_escape(ctx.harness);
    tree.sync(offscreen);
    ensure!(
        tree.find_button_rect("Choose year (2026)").is_none(),
        "Second Escape must close the DatePicker popup"
    );

    let end_time_rect = tree
        .find_combobox_rect("End", |v| v.contains(':'))
        .context("End Time ComboBox bounds not found in Create Event modal")?;
    click_rect_center(ctx.harness, end_time_rect);
    tree.sync(offscreen);
    ensure!(
        tree.has_option(|label| label.contains("30 min") || label.contains("1 hr")),
        "TimePickerPopup must show relative duration hints"
    );
    ctx.capture("33-timepicker-open-dark-wide", out_dir)?;

    press_escape(ctx.harness);
    ctx.controller.editor_open.set(false);
    pump_frames(ctx.harness);
    Ok(())
}

pub(super) fn capture_zh_off_period(ctx: &mut Session<'_>, out_dir: &Path) -> Result<()> {
    ctx.controller.set_view(CalendarView::Month);
    ctx.controller.navigate(true);
    if let Some(jan_first) = chrono::NaiveDate::from_ymd_opt(2027, 1, 1) {
        ctx.controller.select_day_overview(jan_first);
    } else {
        ctx.controller.open_right_pane(RightPaneTab::Details);
    }
    clear_toasts(ctx.harness);
    ctx.capture("30-off-period-zh-rpane-dark-wide", out_dir)?;
    ctx.controller.close_right_pane();
    pump_frames(ctx.harness);
    Ok(())
}
