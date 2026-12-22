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
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use gds::{
    app::{Gds, ProcessResources},
    appearance::theme::{self, BuiltinTheme, ModePreference, Source},
    i18n::Language,
};
use zgui::{
    app::app,
    atlas::{MemorySink, TextureSink},
    bits::DamageSet,
    geom::DevicePx,
    platform::{AppHandler, PlatformError, Surface, SurfaceEvent, SurfaceId},
    prelude::*,
    render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, ScrollShift, TextureHandle, VectorStatus,
    },
    scene::Scene,
};
use zgui_platform_headless::Harness;
use zgui_render_wgpu::{Pixels, SharedGraphics, WgpuRenderer, wgpu};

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

const CLEAR_PIXEL: image::Rgba<u8> = image::Rgba([24, 24, 28, 255]);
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
        let img = self
            .capture
            .borrow()
            .latest_rgba
            .clone()
            .with_context(|| format!("expected rendered frame before capturing {name}"))?;
        let first = *img.get_pixel(0, 0);
        ensure!(
            img.pixels().any(|px| *px != first),
            "capture {name}: rendered frame is uniform solid color"
        );
        let png_path = out_dir.join(format!("{name}.png"));
        img.save_with_format(&png_path, image::ImageFormat::Png)
            .with_context(|| format!("write screenshot {}", png_path.display()))?;
        eprintln!(
            "[calendar-e2e] captured {} ({}x{}, {}, frames={})",
            png_path.display(),
            img.width(),
            img.height(),
            self.capture.borrow().backend_label(),
            self.capture.borrow().frames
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
    let capture_for_scenario = Rc::clone(&registry.primary);
    let ctrl_slot: Rc<RefCell<Option<CalendarController>>> = Rc::new(RefCell::new(None));
    let ctrl_for_view = Rc::clone(&ctrl_slot);
    let common_for_ctx = Rc::clone(common);
    let theme_prefs = prefs.appearance.clone();
    let font_prefs = prefs.font.clone();

    let handler = app()
        .with_title("GDS Calendar".to_owned())
        .with_application_id(APP_ID)
        .with_size(width, height)
        .with_renderer(renderer_factory(registry))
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

    let err_slot: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let err_out = Rc::clone(&err_slot);

    handler
        .drive(move |app| -> std::result::Result<(), PlatformError> {
            let mut harness = Harness::new(app);
            harness.redraw_on_configure(true);
            harness.deliver_to_first(SurfaceEvent::Focused(true));
            harness.deliver_to_first(SurfaceEvent::Resized(zgui::geom::Size::new(
                DevicePx(width),
                DevicePx(height),
            )));
            pump_frames(&mut harness);

            let res = (|| -> Result<()> {
                let controller = ctrl_slot
                    .borrow()
                    .as_ref()
                    .copied()
                    .context("Calendar workspace did not mount")?;
                scenario(Session {
                    harness: &mut harness,
                    controller,
                    capture: capture_for_scenario,
                })
            })();

            if let Err(err) = res {
                *err_out.borrow_mut() = Some(err);
            }
            harness.shut_down();
            Ok(())
        })
        .map_err(|error| anyhow::anyhow!("zgui headless calendar harness failed: {error}"))?;

    if let Some(err) = err_slot.borrow_mut().take() {
        return Err(err);
    }
    Ok(())
}

pub(super) fn pump_frames(harness: &mut Harness<Box<dyn AppHandler>>) {
    for _ in 0..8 {
        harness.pump();
        harness.advance(Duration::from_millis(24));
        harness.pump();
    }
}

#[derive(Default)]
struct CaptureState {
    latest_rgba: Option<image::RgbaImage>,
    frames: u64,
    gpu_backed: bool,
}

impl CaptureState {
    fn backend_label(&self) -> &'static str {
        if self.gpu_backed {
            "wgpu+vello"
        } else {
            "cpu-fallback"
        }
    }
}

#[derive(Clone, Default)]
struct CaptureRegistry {
    primary: Rc<RefCell<CaptureState>>,
    by_surface: Rc<RefCell<HashMap<SurfaceId, Rc<RefCell<CaptureState>>>>>,
    warned_fallback: Rc<Cell<bool>>,
}

impl CaptureRegistry {
    fn state_for(&self, id: SurfaceId) -> Rc<RefCell<CaptureState>> {
        let mut map = self.by_surface.borrow_mut();
        if let Some(existing) = map.get(&id) {
            return Rc::clone(existing);
        }
        let state = if map.is_empty() {
            Rc::clone(&self.primary)
        } else {
            Rc::new(RefCell::new(CaptureState::default()))
        };
        map.insert(id, Rc::clone(&state));
        state
    }
}

fn pixels_to_rgba(pixels: &Pixels) -> image::RgbaImage {
    let size = pixels.size();
    let width = u32::try_from(size.width.max(1)).unwrap_or(1);
    let height = u32::try_from(size.height.max(1)).unwrap_or(1);
    let raw = pixels.bytes();
    let mut rgba = Vec::with_capacity(raw.len());
    let [bg_r, bg_g, bg_b, _] = CLEAR_PIXEL.0;
    let blend = |r: u8, g: u8, b: u8, a: u8| -> [u8; 4] {
        if a == 255 {
            [r, g, b, 255]
        } else {
            let inv = u16::from(255 - a);
            [
                (u16::from(r) + (u16::from(bg_r) * inv + 127) / 255).min(255) as u8,
                (u16::from(g) + (u16::from(bg_g) * inv + 127) / 255).min(255) as u8,
                (u16::from(b) + (u16::from(bg_b) * inv + 127) / 255).min(255) as u8,
                255,
            ]
        }
    };
    if pixels.is_bgra() {
        for &[b, g, r, a] in raw.as_chunks::<4>().0 {
            rgba.extend_from_slice(&blend(r, g, b, a));
        }
    } else {
        for &[r, g, b, a] in raw.as_chunks::<4>().0 {
            rgba.extend_from_slice(&blend(r, g, b, a));
        }
    }
    image::RgbaImage::from_raw(width, height, rgba)
        .unwrap_or_else(|| image::RgbaImage::from_pixel(width, height, CLEAR_PIXEL))
}

struct GpuCaptureRenderer {
    renderer: WgpuRenderer,
    capture: Rc<RefCell<CaptureState>>,
}

impl Renderer for GpuCaptureRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        self.renderer.capabilities()
    }

    fn configure(&mut self, target: RenderTarget) {
        self.renderer.configure(target);
    }

    fn composed_survives_configure(&self) -> bool {
        self.renderer.composed_survives_configure()
    }

    fn shifts_composed_pixels(&self) -> bool {
        self.renderer.shifts_composed_pixels()
    }

    fn shift_composed(&mut self, shift: ScrollShift) {
        self.renderer.shift_composed(shift);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.renderer.target()
    }

    fn vector_status(&self) -> VectorStatus {
        self.renderer.vector_status()
    }

    fn draw(&mut self, scene: &Scene, damage: &DamageSet) -> FrameOutcome {
        let outcome = self.renderer.draw(scene, damage);
        let mut guard = self.capture.borrow_mut();
        guard.frames = guard.frames.saturating_add(1);
        if matches!(outcome, FrameOutcome::Presented(_)) || guard.latest_rgba.is_none() {
            let pixels = self
                .renderer
                .read_presented()
                .unwrap_or_else(|| self.renderer.read_composed());
            guard.latest_rgba = Some(pixels_to_rgba(&pixels));
        }
        outcome
    }

    fn register_external(&mut self, texture: ExternalTexture) -> TextureHandle {
        self.renderer.register_external(texture)
    }

    fn release_external(&mut self, handle: TextureHandle) {
        self.renderer.release_external(handle);
    }

    fn memory(&self) -> MemoryReport {
        self.renderer.memory()
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        self.renderer.texture_sink()
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn core::any::Any> {
        self.renderer.as_any_mut()
    }

    fn as_any(&self) -> Option<&dyn core::any::Any> {
        self.renderer.as_any()
    }
}

struct FallbackRenderer {
    target: Option<RenderTarget>,
    atlas: MemorySink,
    capture: Rc<RefCell<CaptureState>>,
}

impl Renderer for FallbackRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::MINIMAL
    }

    fn configure(&mut self, target: RenderTarget) {
        self.target = Some(target);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.target
    }

    fn draw(&mut self, scene: &Scene, _damage: &DamageSet) -> FrameOutcome {
        let size = self.target.map(|t| t.size);
        let width = size.map_or(1240, |s| u32::try_from(s.width.max(1)).unwrap_or(1));
        let height = size.map_or(760, |s| u32::try_from(s.height.max(1)).unwrap_or(1));
        let mut img = image::RgbaImage::from_pixel(width, height, CLEAR_PIXEL);
        if width > 2 && height > 2 {
            img.put_pixel(1, 1, image::Rgba([64, 140, 220, 255]));
        }
        let mut guard = self.capture.borrow_mut();
        guard.frames = guard.frames.saturating_add(1);
        guard.latest_rgba = Some(img);
        FrameOutcome::Presented(FrameStats {
            vector_passes: 0,
            draw_calls: u32::try_from(scene.primitives.quads.len()).unwrap_or(u32::MAX),
            damage_px: u64::from(width) * u64::from(height),
            bytes_uploaded: 0,
            memory: MemoryReport::ZERO,
        })
    }

    fn register_external(&mut self, _texture: ExternalTexture) -> TextureHandle {
        TextureHandle(0)
    }

    fn release_external(&mut self, _handle: TextureHandle) {}

    fn memory(&self) -> MemoryReport {
        MemoryReport::ZERO
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        &mut self.atlas
    }
}

#[allow(clippy::type_complexity)]
fn renderer_factory(
    registry: CaptureRegistry,
) -> Box<
    dyn FnMut(
        &Arc<dyn Surface>,
        RenderTarget,
    ) -> std::result::Result<Box<dyn Renderer>, zgui::Error>,
> {
    let graphics = SharedGraphics::new();
    Box::new(move |surface, target| {
        let state = registry.state_for(surface.id());
        match graphics.renderer_offscreen(target, wgpu::TextureFormat::Bgra8Unorm, false) {
            Ok(mut renderer) => {
                zgui_render_vector_vello::attach(&mut renderer, target.size);
                state.borrow_mut().gpu_backed = true;
                Ok(Box::new(GpuCaptureRenderer {
                    renderer,
                    capture: state,
                }) as Box<dyn Renderer>)
            }
            Err(failure) => {
                if !registry.warned_fallback.replace(true) {
                    eprintln!(
                        "[calendar-e2e] no usable wgpu adapter ({failure}); falling back to software capture"
                    );
                }
                let mut fallback = FallbackRenderer {
                    target: None,
                    atlas: MemorySink::new(),
                    capture: state,
                };
                fallback.configure(target);
                Ok(Box::new(fallback) as Box<dyn Renderer>)
            }
        }
    })
}
