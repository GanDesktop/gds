//! Headless GPU (`zgui-platform-headless` + `wgpu` + `vello`) visual E2E & gallery harness.
//!
//! Activated when `GDS_E2E_MODE` is set to `driven` or `gallery`. Writes 30 PNG screenshots to
//! `GDS_E2E_ARTIFACTS` (default `target/calendar-e2e`) covering Dark/Light themes, Wide/Compact/
//! Micro viewports, Dual-Timezone Week gutter, right-click `PointMenu` context menu, `Space`
//! `xdg_positioner` Quick-Peek popover, Quick-Add, Create/Edit + VFREEBUSY slots, iTIP RSVP,
//! Loopback CalDAV/webcal sync & ETag conflict resolution, VTODO tasks, Year heatmap (Dark & Light),
//! Go-to-Date modal, Settings, Shortcuts, and 100% Simplified Chinese (`zh-CN`) localization.

mod p0_p1;

use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use gds::{
    app::{Gds, ProcessResources},
    appearance::theme::{self, BuiltinTheme, ModePreference, Source},
    e2e::{
        capture::{
            CaptureRegistry, CaptureState, FallbackMode, renderer_factory, write_png_snapshot,
        },
        driver::{drive_headless, pump_frames, resize_window},
    },
    i18n::Language,
};
use zgui::{app::app, platform::AppHandler, prelude::*};
use zgui_platform_headless::Harness;

use crate::{
    app::APP_ID,
    entities::{
        ClipboardImport, ClipboardLocale, ClipboardOffer, ConflictResolution, MIME_ICAL_UTF8,
        PartStat,
    },
    features::workspace_state::{
        CalendarController, CalendarPreferences, CalendarView, DEMO_TODAY, LaunchContext,
        PreferencesService, RightPaneTab, SettingsCategory, Subpage, demo_fixed_now, open_vdir,
    },
    pages::workspace,
    shared::catalog,
};

const WIDE_SIZE: (f32, f32) = (1240.0, 760.0);
const COMPACT_SIZE: (f32, f32) = (860.0, 700.0);
const MICRO_SIZE: (f32, f32) = (520.0, 640.0);

pub(super) fn try_run() -> Option<Result<()>> {
    let mode = std::env::var("GDS_E2E_MODE").ok()?;
    if !matches!(mode.as_str(), "driven" | "gallery") {
        return None;
    }
    Some(run(&mode))
}

fn artifacts_dir() -> PathBuf {
    std::env::var_os("GDS_E2E_ARTIFACTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/calendar-e2e"))
}

fn run(mode: &str) -> Result<()> {
    let out_dir = artifacts_dir();
    fs::create_dir_all(&out_dir)
        .with_context(|| format!("create E2E artifacts dir {}", out_dir.display()))?;

    let common =
        Rc::new(ProcessResources::new(false, None).context("Start Calendar E2E task supervisor")?);

    let result = match mode {
        "driven" => run_driven(&common, &out_dir),
        "gallery" => run_gallery(&common, &out_dir),
        _ => Ok(()),
    };

    common.supervisor.scope().cancel();
    result
}

#[allow(clippy::too_many_lines)]
fn run_driven(common: &Rc<ProcessResources>, out_dir: &Path) -> Result<()> {
    // 1. Dark Wide (1240x760): Week, Month, Day, Agenda, Year, Quick-Add, Go-to-Date,
    //    Create+VFREEBUSY, RSVP, Settings, Shortcuts, Loopback CalDAV Sync, ETag Conflict Card,
    //    and VTODO Tasks
    run_session(
        common,
        WIDE_SIZE,
        ModePreference::Dark,
        Language::English,
        CalendarView::Week,
        |mut ctx| {
            ctx.capture("01-week-dark-wide", out_dir)?;
            ctx.controller
                .prefs
                .edit(|p| p.show_secondary_tz_gutter = true);
            ctx.capture("22-dual-tz-gutter-dark-wide", out_dir)?;
            ctx.controller
                .prefs
                .edit(|p| p.show_secondary_tz_gutter = false);

            // Canonical right-click PointMenu opened on the selected invitation event
            if let Some(occ) = ctx.controller.selected_occurrence_untracked() {
                ctx.controller
                    .open_event_context_menu(occ.clone(), (620.0, 275.0));
                ctx.capture("23-context-menu-dark-wide", out_dir)?;
                ctx.controller.context_menu.set(None);
                pump_frames(ctx.harness);

                // Space Quick-Peek Popover placed via entities::positioner::place_popup
                ctx.controller.open_quick_peek_at(Some((560.0, 260.0)));
                ctx.capture("24-quick-peek-popover-dark-wide", out_dir)?;
                ctx.controller.quick_peek.set(None);
                pump_frames(ctx.harness);
            }

            // Verify multi-MIME ClipboardOffer -> ClipboardImport roundtrip on the selected event
            if let Some(occ) = ctx.controller.selected_occurrence_untracked() {
                let zone = ctx.controller.prefs.snapshot().display_zone();
                let offer = ClipboardOffer::from_event(&occ.event, zone, ClipboardLocale::En, None);
                let ics_bytes = offer
                    .payload(MIME_ICAL_UTF8)
                    .context("ClipboardOffer must provide text/calendar;charset=utf-8")?;
                let parsed =
                    ClipboardImport::parse(MIME_ICAL_UTF8, ics_bytes, &occ.event.calendar_id)
                        .context("ClipboardImport should decode copied VEVENT")?;
                ensure!(
                    matches!(parsed, ClipboardImport::IcsDocument(ref doc) if !doc.events.is_empty()),
                    "ClipboardImport must yield a non-empty IcsDocument"
                );
            }

            ctx.controller.set_view(CalendarView::Month);
            ctx.capture("02-month-dark-wide", out_dir)?;

            ctx.controller.set_view(CalendarView::Day);
            ctx.capture("03-day-dark-wide", out_dir)?;

            ctx.controller.set_view(CalendarView::Agenda);
            ctx.capture("04-agenda-dark-wide", out_dir)?;

            // 5th View: 12-Month Year Heatmap (Dark)
            ctx.controller.set_view(CalendarView::Year);
            ctx.capture("18-year-heatmap-dark-wide", out_dir)?;

            // Inline Quick-Add with live parsed preview chips
            ctx.controller.set_view(CalendarView::Week);
            ctx.controller.quick_add_open.set(true);
            ctx.controller.quick_add_text.set(
                "Wayland Input Method Sync tomorrow 14:00-15:30 @Matrix #wayland-oss !15m"
                    .to_owned(),
            );
            ctx.capture("05-quick-add-dark-wide", out_dir)?;
            ensure!(
                ctx.controller.commit_quick_add(),
                "Quick-Add commit should succeed for valid input"
            );

            // Go to Date (`G`) Modal (Dark, zero toasts)
            clear_toasts(ctx.harness);
            ctx.controller.go_today();
            ctx.controller.open_go_to_date();
            ctx.capture("19-go-to-date-modal-dark-wide", out_dir)?;
            ctx.controller.go_to_date_open.set(false);
            pump_frames(ctx.harness);

            // Create Event modal (open slot 18:00 — crisp 2-tab dialog, zero toasts; 16:00 overlaps Berlin event)
            clear_toasts(ctx.harness);
            ctx.controller.select_first_event_on(DEMO_TODAY);
            ctx.controller.open_create_at(DEMO_TODAY, 18);
            ctx.capture("06-create-modal-dark-wide", out_dir)?;
            // Conflict-aware free-slot recommendations (overlaps 14:00 event on DEMO_TODAY)
            ctx.controller.open_create_at(DEMO_TODAY, 14);
            ctx.capture("16-freebusy-modal-dark-wide", out_dir)?;
            ctx.controller.editor_open.set(false);
            pump_frames(ctx.harness);

            // Invitation RSVP: select the real METHOD:REQUEST invitation, Accept & verify METHOD:REPLY
            ensure!(
                ctx.controller.select_first_invitation(),
                "expected a bundled METHOD:REQUEST invitation fixture"
            );
            ctx.controller.respond_selected(PartStat::Accepted);
            ensure!(
                ctx.controller
                    .last_reply_ics
                    .get_untracked()
                    .is_some_and(|ics| ics.contains("METHOD:REPLY")),
                "RSVP Accept must produce an iTIP METHOD:REPLY document"
            );
            ctx.controller.open_right_pane(RightPaneTab::Details);
            ctx.capture("07-invitation-rsvp-dark-wide", out_dir)?;
            ctx.controller.close_right_pane();

            clear_toasts(ctx.harness);

            // Settings (Calendar tab)
            ctx.controller.settings_tab.set(SettingsCategory::Calendar);
            ctx.controller.subpage.set(Some(Subpage::Settings));
            ctx.capture("08-settings-dark-wide", out_dir)?;

            // Shortcuts reference subpage
            ctx.controller.subpage.set(Some(Subpage::Shortcuts));
            ctx.capture("09-shortcuts-dark-wide", out_dir)?;

            // Loopback CalDAV + webcal:// + simulated remote push incremental RFC 6578 sync
            let (cols, _) = ctx.controller.snapshot_collections_and_events();
            let vdir_root = ctx.controller.vdir_root_path();
            let store_snap = ctx.controller.snapshot_store();
            let ctrl_cb = ctx.controller;
            ctx.controller.caldav.run_e2e_demo_roundtrip(
                cols,
                vdir_root,
                store_snap,
                &common.supervisor,
                move |next, summary| {
                    ctrl_cb.replace_store(next);
                    ctrl_cb.status_text.set(summary);
                },
            )?;
            ensure!(
                !ctx.controller.caldav.sync_token.get_untracked().is_empty(),
                "CalDAV loopback sync must populate RFC 6578 sync-token"
            );
            ensure!(
                ctx.controller.caldav.synced_etags.get_untracked() > 0,
                "CalDAV loopback sync must track remote ETags"
            );
            clear_toasts(ctx.harness);
            ctx.controller.settings_tab.set(SettingsCategory::Storage);
            ctx.controller.subpage.set(Some(Subpage::Settings));
            ctx.capture("14-caldav-sync-dark-wide", out_dir)?;

            // Interactive CalDAV ETag Conflict Card capture + resolution verification
            ctx.controller.caldav.run_e2e_inject_conflict(
                ctx.controller.vdir_root_path(),
                ctx.controller.snapshot_store(),
                ctx.controller.now_utc(),
                &common.supervisor,
                move |next, summary| {
                    ctrl_cb.replace_store(next);
                    ctrl_cb.status_text.set(summary);
                },
            )?;
            ensure!(
                !ctx.controller.caldav.conflicts.get_untracked().is_empty(),
                "CalDAV conflict injection must surface a real SyncConflict"
            );
            clear_toasts(ctx.harness);
            ctx.capture("20-caldav-conflict-dark-wide", out_dir)?;
            ctx.controller.caldav.run_e2e_resolve_first_conflict(
                ConflictResolution::KeepLocalForcePush,
                ctx.controller.vdir_root_path(),
                ctx.controller.snapshot_store(),
                &common.supervisor,
                move |next, summary| {
                    ctrl_cb.replace_store(next);
                    ctrl_cb.status_text.set(summary);
                },
            )?;
            ensure!(
                ctx.controller.caldav.conflicts.get_untracked().is_empty(),
                "Resolving the CalDAV conflict must clear the conflict card"
            );

            // VTODO Tasks workspace: verify bundled vdir VTODOs loaded, ensure both Open & Completed show
            let todos = ctx.controller.todos.get_untracked();
            ensure!(
                !todos.is_empty(),
                "expected bundled VTODO fixtures in vdir/work/"
            );
            if let Some(open_item) = todos
                .iter()
                .find(|t| t.status != crate::entities::TodoStatus::Completed)
            {
                ctx.controller.toggle_todo(&open_item.uid);
            }
            ctx.controller.create_todo(
                "Verify RFC 6578 sync-token delta UI".to_owned(),
                1,
                Some(DEMO_TODAY + chrono::Duration::days(1)),
            );
            ctx.controller.subpage.set(Some(Subpage::Tasks));
            clear_toasts(ctx.harness);
            ctx.capture("15-tasks-vtodo-dark-wide", out_dir)?;
            p0_p1::capture_p0_p1(&mut ctx, out_dir)?;
            Ok(())
        },
    )?;

    // 2. Light Wide (1240x760): Week, Month & Year Heatmap
    run_session(
        common,
        WIDE_SIZE,
        ModePreference::Light,
        Language::English,
        CalendarView::Week,
        |mut ctx| {
            ctx.capture("10-week-light-wide", out_dir)?;
            ctx.controller.set_view(CalendarView::Month);
            ctx.capture("11-month-light-wide", out_dir)?;
            ctx.controller.set_view(CalendarView::Year);
            ctx.capture("21-year-heatmap-light-wide", out_dir)?;
            Ok(())
        },
    )?;

    // 3. Compact (860x700) Dark
    run_session(
        common,
        COMPACT_SIZE,
        ModePreference::Dark,
        Language::English,
        CalendarView::Week,
        |mut ctx| {
            ctx.capture("12-compact-860x700-dark", out_dir)?;
            Ok(())
        },
    )?;

    // 4. Micro (520x640) Dark
    run_session(
        common,
        MICRO_SIZE,
        ModePreference::Dark,
        Language::English,
        CalendarView::Agenda,
        |mut ctx| {
            ctx.capture("13-micro-520x640-dark", out_dir)?;
            Ok(())
        },
    )?;

    // 5. 100% Simplified Chinese (`zh-CN`) Wide (1240x760) Dark
    run_session(
        common,
        WIDE_SIZE,
        ModePreference::Dark,
        Language::Chinese,
        CalendarView::Week,
        |mut ctx| {
            ctx.capture("17-zh-cn-week-dark-wide", out_dir)?;
            p0_p1::capture_zh_off_period(&mut ctx, out_dir)?;
            Ok(())
        },
    )?;

    Ok(())
}

fn run_gallery(common: &Rc<ProcessResources>, out_dir: &Path) -> Result<()> {
    run_driven(common, out_dir)
}

pub(super) fn clear_toasts(harness: &mut Harness<Box<dyn AppHandler>>) {
    for _ in 0..8 {
        harness.advance(Duration::from_secs(2));
        harness.pump();
    }
}

pub(super) struct Session<'a> {
    pub(super) harness: &'a mut Harness<Box<dyn AppHandler>>,
    pub(super) controller: CalendarController,
    capture: Rc<RefCell<CaptureState>>,
}

impl Session<'_> {
    pub(super) fn capture(&mut self, name: &str, out_dir: &Path) -> Result<()> {
        pump_frames(self.harness);
        let png_path = write_png_snapshot(name, &self.capture, out_dir)?;
        let guard = self.capture.borrow();
        let (width, height) = guard
            .latest_rgba()
            .map_or((0, 0), |img| (img.width(), img.height()));
        eprintln!(
            "[calendar-e2e] captured {} ({}x{}, {}, frames={})",
            png_path.display(),
            width,
            height,
            guard.backend_label(),
            guard.frames(),
        );
        Ok(())
    }
}

fn run_session(
    common: &Rc<ProcessResources>,
    (width, height): (f32, f32),
    mode: ModePreference,
    language: Language,
    initial_view: CalendarView,
    scenario: impl FnOnce(Session<'_>) -> Result<()>,
) -> Result<()> {
    let temp = tempfile::tempdir().context("create temp vdir for E2E session")?;
    let (repo, store, _) = open_vdir(temp.path().to_path_buf(), true)?;
    let repo_root = repo.root().to_path_buf();
    let repo_slot = Rc::new(RefCell::new(Some(repo)));

    let prefs = CalendarPreferences {
        language: Some(language),
        appearance: theme::Appearance {
            source: Source::Builtin,
            builtin: BuiltinTheme::Bamboo,
            mode,
            content_opacity: 1.0,
            sidebar_opacity: 1.0,
            rounded_corners: false,
        },
        animations_enabled: Some(false),
        user_email: "atlas@gds.dev".to_owned(),
        ..CalendarPreferences::default()
    };
    let fixed_now = demo_fixed_now(prefs.display_zone());
    let loaded_catalog = catalog(language)?;

    let registry = CaptureRegistry::default();
    let capture_for_scenario = Rc::clone(registry.primary());
    let ctrl_slot: Rc<RefCell<Option<CalendarController>>> = Rc::new(RefCell::new(None));
    let ctrl_for_view = Rc::clone(&ctrl_slot);
    let common_for_ctx = Rc::clone(common);
    let theme_prefs = prefs.appearance.clone();
    let font_prefs = prefs.font.clone();

    let handler = app()
        .with_title("GDS Calendar".to_owned())
        .with_application_id(APP_ID)
        .with_size(width, height)
        .with_renderer(renderer_factory(
            registry,
            "[calendar-e2e]",
            FallbackMode::Placeholder,
        ))
        .with_context(move || {
            let gds = common_for_ctx.install_gds();
            gds.appearance().motion().set_enabled(false);
            let _ = gds.appearance().theme().apply(&theme_prefs);
            let _ = gds.appearance().typography().apply(&font_prefs);
            gds.i18n().install_catalog(loaded_catalog);
        })
        .into_handler(move || {
            let _ = Gds::current().appearance().install_window_sheet();
            let prefs_svc = PreferencesService::new(prefs.clone(), None);
            let repo = repo_slot
                .borrow_mut()
                .take()
                .unwrap_or_else(|| crate::entities::VdirRepository::new(repo_root.clone()));
            let controller = CalendarController::new(
                prefs_svc,
                repo,
                store.clone(),
                LaunchContext {
                    initial_view,
                    initial_date: DEMO_TODAY,
                    fixed_now: Some(fixed_now),
                    cli_ics_files: Vec::new(),
                    auto_caldav_demo: false,
                    open_new_event: false,
                    headless: true,
                },
            );
            *ctrl_for_view.borrow_mut() = Some(controller);
            workspace::mount(controller)
        })
        .context("build headless GDS Calendar application")?;

    drive_headless(
        handler,
        "zgui headless calendar harness failed",
        move |harness| {
            resize_window(harness, width, height);
            let controller = ctrl_slot
                .borrow()
                .as_ref()
                .copied()
                .context("Calendar workspace did not mount")?;
            scenario(Session {
                harness,
                controller,
                capture: capture_for_scenario,
            })
        },
    )
}
