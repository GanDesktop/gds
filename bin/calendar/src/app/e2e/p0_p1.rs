//! Additional P0/P1 visual E2E captures: Command Palette, Big Year planner, Tasks Dock,
//! and open DatePicker / Year dropdown / TimePicker popups.

use std::cell::Cell;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use gds::e2e::{
    a11y::SemanticStore,
    driver::{pump_frames, send_click, send_key},
};
use zgui::geom::{Css, CssPx, Point};
use zgui::platform::AppHandler;
use zgui::prelude::*;
use zgui::vocab::{KeyCode, KeyEvent, Modifiers, NamedKey, PhysicalKey, PointerButton, Role};
use zgui_platform_headless::Harness;

use super::{Session, clear_toasts};
use crate::{
    entities::{TodoStatus, YearDisplayMode},
    features::workspace_state::{CalendarView, DEMO_TODAY, RightPaneTab},
};

fn find_combobox_center(
    tree: &SemanticStore,
    label: &str,
    value_pred: impl Fn(&str) -> bool,
) -> Option<Point<CssPx, Css>> {
    tree.resolved_live_nodes().into_iter().find_map(|node| {
        (node.role == Role::ComboBox
            && node.label.as_deref() == Some(label)
            && node.value.as_deref().is_some_and(&value_pred))
        .then(|| node.center())
        .flatten()
    })
}

fn find_button_center(tree: &SemanticStore, label: &str) -> Option<Point<CssPx, Css>> {
    tree.find_exact(Some(Role::Button), label)?.center()
}

fn has_option(tree: &SemanticStore, pred: impl Fn(&str) -> bool) -> bool {
    tree.resolved_live_nodes()
        .into_iter()
        .any(|node| node.role == Role::ListBoxOption && node.label.as_deref().is_some_and(&pred))
}

fn press_escape(harness: &mut Harness<Box<dyn AppHandler>>, ts: &Cell<u64>) {
    send_key(
        harness,
        KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
        Modifiers::NONE,
        ts,
    );
}

pub(super) fn capture_p0_p1(ctx: &mut Session<'_>, out_dir: &Path) -> Result<()> {
    // 25. Command Palette (Ctrl+K)
    ctx.controller.subpage.set(None);
    ctx.controller.set_view(CalendarView::Week);
    clear_toasts(ctx.harness);
    ctx.controller.toggle_command_palette();
    let sync_matches = {
        let _non_reactive = zgui::reactive::enter_non_reactive_zone();
        ctx.controller.search_palette_items("sync")
    };
    ensure!(
        !sync_matches.is_empty(),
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
    let ts = Cell::new(0u64);
    let mut tree = SemanticStore::default();
    capture_picker_popups(ctx, &mut tree, &ts, out_dir)?;
    capture_week_rpane_aligned(ctx, &mut tree, &ts, out_dir)?;
    Ok(())
}

fn capture_week_rpane_aligned(
    ctx: &mut Session<'_>,
    tree: &mut SemanticStore,
    ts: &Cell<u64>,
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

    tree.ingest_from(ctx.harness);
    let target_day =
        chrono::NaiveDate::from_ymd_opt(2026, 12, 10).context("valid target day 2026-12-10")?;
    let target_label = crate::shared::time::format_date_full(target_day);
    let day_head_center = find_button_center(tree, &target_label)
        .with_context(|| format!("Week header button '{target_label}' not found"))?;
    send_click(ctx.harness, day_head_center, PointerButton::Primary, ts);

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
    tree: &mut SemanticStore,
    ts: &Cell<u64>,
    out_dir: &Path,
) -> Result<()> {
    ctx.controller.set_view(CalendarView::Week);
    ctx.controller.open_create_at(DEMO_TODAY, 14);
    clear_toasts(ctx.harness);
    pump_frames(ctx.harness);

    tree.ingest_from(ctx.harness);

    let start_date_center = find_combobox_center(tree, "Start", |v| !v.contains(':'))
        .context("Start Date ComboBox bounds not found in Create Event modal")?;
    send_click(ctx.harness, start_date_center, PointerButton::Primary, ts);
    tree.ingest_from(ctx.harness);
    ensure!(
        find_button_center(tree, "Choose year (2026)").is_some(),
        "DatePickerPopup must expose 'Choose year (2026)' trigger"
    );
    ctx.capture("31-datepicker-open-dark-wide", out_dir)?;

    let year_btn_center = find_button_center(tree, "Choose year (2026)")
        .context("Year dropdown trigger bounds not found")?;
    send_click(ctx.harness, year_btn_center, PointerButton::Primary, ts);
    tree.ingest_from(ctx.harness);
    ensure!(
        has_option(tree, |label| label == "2026"),
        "Year dropdown menu must contain option '2026'"
    );
    ctx.capture("32-datepicker-year-dropdown-dark-wide", out_dir)?;

    // First Escape closes only the Year dropdown; second closes the DatePicker popup.
    press_escape(ctx.harness, ts);
    tree.ingest_from(ctx.harness);
    ensure!(
        !has_option(tree, |label| label == "2026")
            && find_button_center(tree, "Choose year (2026)").is_some(),
        "First Escape must close only the Year dropdown while keeping DatePicker open"
    );
    press_escape(ctx.harness, ts);
    tree.ingest_from(ctx.harness);
    ensure!(
        find_button_center(tree, "Choose year (2026)").is_none(),
        "Second Escape must close the DatePicker popup"
    );

    let end_time_center = find_combobox_center(tree, "End", |v| v.contains(':'))
        .context("End Time ComboBox bounds not found in Create Event modal")?;
    send_click(ctx.harness, end_time_center, PointerButton::Primary, ts);
    tree.ingest_from(ctx.harness);
    ensure!(
        has_option(tree, |label| label.contains("30 min")
            || label.contains("1 hr")),
        "TimePickerPopup must show relative duration hints"
    );
    ctx.capture("33-timepicker-open-dark-wide", out_dir)?;

    press_escape(ctx.harness, ts);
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
