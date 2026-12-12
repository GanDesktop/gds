//! End-to-end scenarios verifying business logic, row/column alignment, zero layout shock,
//! smooth animation, and multi-theme/multi-viewport visual integrity.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use gds::{
    app::ProcessResources,
    i18n::{Language, text_untracked as text},
};
use zgui::geom::{Css, CssPx, Point};
use zgui::prelude::GetUntracked;
use zgui::vocab::{KeyCode, KeyEvent, Modifiers, NamedKey, PhysicalKey, Role};

use crate::{
    entities::workspace::display::{Palette, Update},
    features::transport::monitor::Hub,
};

use super::a11y::SemanticStore;
use super::assertions::{Bounds, GeometryReport};
use super::driver::{
    COMPACT_HEIGHT, COMPACT_WIDTH, HeadlessMail, MICRO_HEIGHT, MICRO_WIDTH, MailLaunch,
    WIDE_HEIGHT, WIDE_WIDTH, capture_checkpoint, pump_frames, resize_window, run_headless_mail,
    send_click, send_click_no_pump, send_hover, send_key, send_wheel, step_frame, type_chars,
    wait_until,
};
use super::fixtures;

fn artifacts_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os("GDS_E2E_ARTIFACTS") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => std::env::temp_dir().join(format!("gds-mail-e2e-{}", std::process::id())),
    };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn label_of(node: &super::a11y::ResolvedNode) -> String {
    node.label
        .clone()
        .or_else(|| node.value.clone())
        .unwrap_or_else(|| format!("{:?}#{}", node.role, node.id))
}

fn bright_fraction(img: &image::RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) -> f32 {
    let x1 = x1.min(img.width());
    let y1 = y1.min(img.height());
    let mut bright = 0_u64;
    let mut total = 0_u64;
    for y in y0.min(y1)..y1 {
        for x in x0.min(x1)..x1 {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            if r > 180 && g > 180 && b > 180 {
                bright += 1;
            }
            total += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        bright as f32 / total as f32
    }
}

fn collect_bounds(nodes: &[super::a11y::ResolvedNode]) -> Vec<(String, Bounds)> {
    nodes
        .iter()
        .filter_map(|n| n.bounds.map(|b| (label_of(n), b)))
        .collect()
}

pub(super) fn run_driven(common: &Rc<ProcessResources>, hub: Arc<Hub>, strict: bool) -> Result<()> {
    let artifacts = artifacts_dir()?;
    let seeded = fixtures::seed()?;
    let mut report = GeometryReport::default();

    // Primary wide dark-theme interactive suite (Chinese UI matching daily desktop usage).
    run_headless_mail(
        MailLaunch {
            width: WIDE_WIDTH,
            height: WIDE_HEIGHT,
            language: Language::Chinese,
            palette: Palette::Dark,
            animations_enabled: false,
            account: seeded.primary.clone(),
        },
        common,
        hub.clone(),
        |session| {
            let HeadlessMail {
                harness,
                mail,
                registry,
            } = session;
            let capture = registry.primary();
            let ts = Cell::new(100_u64);
            let mut semantic = SemanticStore::default();

            // Wait for seeded inbox messages and the initial Blitz HTML surface to paint.
            ensure!(
                wait_until(harness, Duration::from_secs(5), |h| {
                    semantic.ingest_from(h);
                    let ready_text = capture.borrow().frames() > 0
                        && semantic.has_text("Q4 产品路线图与界面评审");
                    if !ready_text {
                        return false;
                    }
                    if !capture.borrow().gpu_backed() {
                        return true;
                    }
                    capture
                        .borrow()
                        .latest_rgba()
                        .is_some_and(|img| bright_fraction(&img, 720, 380, 1140, 720) > 0.25)
                }),
                "01: seeded inbox messages or HTML surface did not render (frames={}, dump={})",
                capture.borrow().frames(),
                semantic.dump()
            );
            capture_checkpoint(
                "01-inbox-split",
                harness,
                &mut semantic,
                capture,
                &artifacts,
            )?;

            // --- Pillar 1 & Visual: Downward HTML Scroll Clipping & Continuity ---
            let reader_subject_y_before = semantic
                .find_exact(Some(Role::Heading), "Q4 产品路线图与界面评审")
                .and_then(|n| n.bounds)
                .map(|b| b.y0);
            let before_scroll_img = capture.borrow().latest_rgba();
            let reader_pt = Point::<CssPx, Css>::new(CssPx(940.0), CssPx(480.0));
            for _ in 0..4 {
                send_wheel(harness, reader_pt, 8.0, &ts);
            }
            // Allow discrete wheel momentum and any Blitz overscan slice update to settle.
            for _ in 0..24 {
                step_frame(harness, 20);
            }
            // Trigger a toolbar repaint while the HTML external surface is scrolled past y = 0.
            send_hover(
                harness,
                Point::<CssPx, Css>::new(CssPx(940.0), CssPx(24.0)),
                &ts,
            );
            send_hover(harness, reader_pt, &ts);
            capture_checkpoint(
                "01b-reader-scrolled",
                harness,
                &mut semantic,
                capture,
                &artifacts,
            )?;
            let reader_subject_y_after = semantic
                .find_exact(Some(Role::Heading), "Q4 产品路线图与界面评审")
                .and_then(|n| n.bounds)
                .map(|b| b.y0);
            let scrolled_distance = match (reader_subject_y_before, reader_subject_y_after) {
                (Some(y0), Some(y1)) => y0 - y1,
                _ => 0.0,
            };
            report.record(
                "logic",
                "reader.html_scroll_moves_document",
                scrolled_distance >= 200.0,
                format!(
                    "subject y moved by {scrolled_distance:.1}px (before={reader_subject_y_before:?}, after={reader_subject_y_after:?})"
                ),
            );
            if capture.borrow().gpu_backed()
                && let (Some(before_img), Some(after_img)) =
                    (before_scroll_img.as_ref(), capture.borrow().latest_rgba())
            {
                let toolbar_before = bright_fraction(before_img, 640, 4, 1200, 86);
                let toolbar_after = bright_fraction(&after_img, 640, 4, 1200, 86);
                let toolbar_delta = (toolbar_after - toolbar_before).abs();
                report.record(
                    "visual",
                    "reader.html_scroll_no_toolbar_bleed",
                    toolbar_delta <= 0.03,
                    format!(
                        "toolbar bright fraction before={toolbar_before:.3}, after={toolbar_after:.3}, delta={toolbar_delta:.3}"
                    ),
                );
                let lower_body = bright_fraction(&after_img, 740, 520, 1140, 760);
                report.record(
                    "visual",
                    "reader.html_scroll_lower_body_visible",
                    lower_body >= 0.35,
                    format!("lower scrollport bright fraction after scroll={lower_body:.3}"),
                );
            }
            // Return to top of document before subsequent checks.
            for _ in 0..4 {
                send_wheel(harness, reader_pt, -12.0, &ts);
            }
            for _ in 0..24 {
                step_frame(harness, 20);
            }
            semantic.ingest_from(harness);

            // --- Pillar 1 & 3: Toolbar alignment & bounds ---
            let toolbar_btns = collect_bounds(&semantic.buttons_in_band(0.0, 48.0));
            report.check_row_aligned("inbox.toolbar.row", &toolbar_btns, 1.5, 1.5);
            report.check_no_overlap_or_clip(
                "inbox.toolbar.bounds",
                f64::from(WIDE_WIDTH),
                f64::from(WIDE_HEIGHT),
                &toolbar_btns,
            );

            // --- Pillar 3: Split-pane 44px header continuity (exclude sidebar x0 < 224) ---
            let pane_header_btns: Vec<(String, Bounds)> = semantic
                .buttons_in_band(48.0, 92.0)
                .into_iter()
                .filter(|n| n.bounds.is_some_and(|b| b.x0 >= 220.0))
                .filter_map(|n| n.bounds.map(|b| (label_of(&n), b)))
                .collect();
            report.check_row_aligned("inbox.pane_headers.row", &pane_header_btns, 1.5, 1.5);

            // Check sidebar account switcher aligns in the same 44px top header band!
            let switcher_bounds = semantic
                .find_contains(Some(Role::Button), &text("mail-account-switch"))
                .and_then(|n| n.bounds);
            let select_btn = semantic.find_exact(Some(Role::Button), &text("mail-org-select"));
            let reply_btn = semantic.find_exact(Some(Role::Button), &text("mail-reply"));
            if let (Some(left_b), Some(right_b)) = (
                select_btn.as_ref().and_then(|n| n.bounds),
                reply_btn.as_ref().and_then(|n| n.bounds),
            ) {
                report.check_y_aligned(
                    "inbox.pane_headers.vertical_center",
                    "folder_header.select.cy",
                    left_b.cy(),
                    "reader_bar.reply.cy",
                    right_b.cy(),
                    1.5,
                );
                if let Some(sw_b) = switcher_bounds {
                    report.check_y_aligned(
                        "inbox.sidebar_header_aligned_with_panes",
                        "sidebar.switcher.cy",
                        sw_b.cy(),
                        "folder_header.select.cy",
                        left_b.cy(),
                        2.0,
                    );
                }
            } else {
                report.record(
                    "alignment",
                    "inbox.pane_headers.vertical_center",
                    false,
                    format!("missing controls: select={select_btn:?}, reply={reply_btn:?}"),
                );
            }

            // Verify top-level sidebar nav items share exact left rail (excluding nested child folders).
            let sidebar_top_items: Vec<(String, Bounds)> = semantic
                .resolved_live_nodes()
                .into_iter()
                .filter(|n| {
                    n.role == Role::Button
                        && !n.label.as_deref().is_some_and(|l| l.contains('/'))
                        && n.bounds.is_some_and(|b| {
                            b.x0 < 210.0 && b.y0 > 96.0 && b.height() >= 30.0 && b.height() <= 40.0
                        })
                })
                .filter_map(|n| n.bounds.map(|b| (label_of(&n), b)))
                .collect();
            report.check_column_aligned("sidebar.nav_items.left_rail", &sidebar_top_items, 1.5);

            // Verify no clipped or overlapping interactive controls across the wide workspace.
            let all_interactive = collect_bounds(&semantic.interactive_nodes());
            report.check_no_overlap_or_clip(
                "inbox.wide.interactive_bounds",
                f64::from(WIDE_WIDTH),
                f64::from(WIDE_HEIGHT),
                &all_interactive,
            );

            // Verify account switcher displays provider identity ("Google 邮箱").
            let has_provider = semantic.has_text("Google 邮箱");
            report.record(
                "logic",
                "sidebar.account_provider_visible",
                has_provider,
                if has_provider {
                    "Google 邮箱 displayed in sidebar account switcher"
                } else {
                    "Provider label missing in sidebar"
                },
            );

            // --- Pillar 2: Multi-Select Zero-Shock Check ---
            let first_row_before = semantic
                .find_contains(Some(Role::ListBoxOption), "Q4 产品路线图与界面评审")
                .and_then(|n| n.bounds);
            let first_subject_before = semantic
                .find_exact(None, "Q4 产品路线图与界面评审")
                .filter(|n| n.bounds.is_some_and(|b| b.x0 < 600.0))
                .and_then(|n| n.bounds);
            let reply_before = reply_btn.as_ref().and_then(|n| n.bounds);
            let footer_before = semantic.footer_anchor(f64::from(WIDE_HEIGHT));
            if let (Some(contacts_b), Some(fb)) = (
                semantic
                    .find_exact(Some(Role::Button), &text("mail-contacts"))
                    .and_then(|n| n.bounds),
                footer_before,
            ) {
                report.check_y_aligned(
                    "footer.contacts_aligned_with_status_bar",
                    "footer.contacts.cy",
                    contacts_b.cy(),
                    "footer.status.cy",
                    fb.cy(),
                    1.5,
                );
            }

            if let Some(pos) = select_btn.as_ref().and_then(|n| n.center()) {
                send_click(harness, pos, &ts);
                semantic.ingest_from(harness);
                capture_checkpoint(
                    "02-multiselect",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;

                let first_row_after = semantic
                    .find_contains(Some(Role::ListBoxOption), "Q4 产品路线图与界面评审")
                    .and_then(|n| n.bounds);
                let first_subject_after = semantic
                    .find_exact(None, "Q4 产品路线图与界面评审")
                    .filter(|n| n.bounds.is_some_and(|b| b.x0 < 600.0))
                    .and_then(|n| n.bounds);
                let reply_after = semantic
                    .find_exact(Some(Role::Button), &text("mail-reply"))
                    .and_then(|n| n.bounds);

                report.check_no_shock(
                    "multiselect.list_row_no_vertical_jump",
                    first_row_before,
                    first_row_after,
                    1.0,
                    1.0,
                );
                report.check_no_shock(
                    "multiselect.row_text_no_horizontal_jump",
                    first_subject_before,
                    first_subject_after,
                    1.5,
                    1.5,
                );
                report.check_no_shock(
                    "multiselect.reader_bar_stable",
                    reply_before,
                    reply_after,
                    0.5,
                    0.5,
                );

                // Exit multi-select mode cleanly ("完成" / mail-batch-done).
                let done_btn = semantic
                    .find_exact(Some(Role::Button), &text("mail-batch-done"))
                    .or_else(|| semantic.find_exact(Some(Role::Button), &text("mail-done")));
                if let Some(done_pos) = done_btn.as_ref().and_then(|n| n.center()) {
                    send_click(harness, done_pos, &ts);
                    semantic.ingest_from(harness);
                }
                let exited_multiselect = semantic
                    .find_exact(Some(Role::Button), &text("mail-org-select"))
                    .is_some();
                report.record(
                    "logic",
                    "multiselect.exits_cleanly",
                    exited_multiselect,
                    if exited_multiselect {
                        "Multi-select exited cleanly back to normal folder header"
                    } else {
                        "Multi-select failed to exit back to normal folder header"
                    },
                );
            }

            // --- Pillar 1 & 2: Reading View Popover & Mode Controls ---
            if let Some(view_pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-reader-view"))
                .or_else(|| semantic.find_contains(Some(Role::Button), &text("mail-mode-original")))
                .and_then(|n| n.center())
            {
                send_click(harness, view_pos, &ts);
                semantic.ingest_from(harness);
                capture_checkpoint(
                    "03-reader-popover",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
                let has_remote_toggle = semantic.has_text(&text("mail-reader-remote-images"));
                let has_paper_toggle = semantic.has_text(&text("mail-reader-paper-sheet"));
                report.record(
                    "logic",
                    "reader.popover.remote_images_toggle",
                    has_remote_toggle && has_paper_toggle,
                    format!("remote_images={has_remote_toggle}, paper_sheet={has_paper_toggle}"),
                );
                send_key(
                    harness,
                    KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
                    Modifiers::NONE,
                    &ts,
                );
                semantic.ingest_from(harness);
            }

            // --- Pillar 1: Security Spoofing Email & Envelope Expand ---
            if let Some(spoof_pos) = semantic
                .find_contains(Some(Role::ListBoxOption), "账户安全提醒")
                .and_then(|n| n.center())
            {
                send_click(harness, spoof_pos, &ts);
                wait_until(harness, Duration::from_secs(2), |h| {
                    semantic.ingest_from(h);
                    semantic.has_text("alert@unverified-relay.example")
                        || semantic.has_text("Security Notice")
                });
                let has_proof = semantic
                    .find_exact(Some(Role::Button), &text("mail-image-privacy"))
                    .is_some()
                    && semantic.has_text("Sender");
                report.record(
                    "logic",
                    "security.spoofing_proof_visible",
                    has_proof,
                    if has_proof {
                        "Spoofing warning banner & privacy details button rendered cleanly"
                    } else {
                        "Spoofing warning banner or privacy details button missing"
                    },
                );
                let spoof_interactive = collect_bounds(&semantic.interactive_nodes());
                report.check_no_overlap_or_clip(
                    "security.spoofing_envelope_no_overlap_or_clip",
                    f64::from(WIDE_WIDTH),
                    f64::from(WIDE_HEIGHT),
                    &spoof_interactive,
                );
                capture_checkpoint(
                    "04-security-envelope",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
            }

            // --- Pillar 1: Account Switcher Keyboard Access ---
            let switcher = semantic.find_contains(Some(Role::Button), &text("mail-account-switch"));
            if let Some(sw) = switcher.as_ref().and_then(|n| n.center()) {
                send_click(harness, sw, &ts);
                semantic.ingest_from(harness);
                let menu_opened = semantic.has_text("Atlas Work");
                report.record(
                    "logic",
                    "sidebar.account_switcher_opens",
                    menu_opened,
                    if menu_opened {
                        "Account switcher menu lists secondary Fastmail account"
                    } else {
                        "Secondary account not visible in switcher menu"
                    },
                );
                capture_checkpoint(
                    "06-account-switcher",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
                send_key(
                    harness,
                    KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
                    Modifiers::NONE,
                    &ts,
                );
                // Press Enter while switcher has focus to test keyboard accessibility.
                send_key(
                    harness,
                    KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter)),
                    Modifiers::NONE,
                    &ts,
                );
                semantic.ingest_from(harness);
                let kb_opened = semantic.has_text("Atlas Work");
                report.record(
                    "logic",
                    "sidebar.account_switcher_keyboard_enter",
                    kb_opened,
                    if kb_opened {
                        "Enter key opens account switcher menu"
                    } else {
                        "Enter key did NOT open account switcher menu"
                    },
                );
                send_key(
                    harness,
                    KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
                    Modifiers::NONE,
                    &ts,
                );
                semantic.ingest_from(harness);
            }

            // --- Pillar 1, 2, 3: Compose Flow & Floating Autocomplete Zero-Shock ---
            if let Some(compose_pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-compose"))
                .and_then(|n| n.center())
            {
                send_click(harness, compose_pos, &ts);
                wait_until(harness, Duration::from_secs(2), |h| {
                    semantic.ingest_from(h);
                    semantic.has_text(&text("mail-send-now"))
                });
                capture_checkpoint("07-compose", harness, &mut semantic, capture, &artifacts)?;

                // Check compose bottom action bar button alignment (exclude sidebar x0 < 220).
                let send_bounds = semantic
                    .find_exact(Some(Role::Button), &text("mail-send-now"))
                    .and_then(|n| n.bounds);
                if let Some(sb) = send_bounds {
                    let bar_btns: Vec<(String, Bounds)> = semantic
                        .buttons_in_band(sb.y0 - 8.0, sb.y1 + 8.0)
                        .into_iter()
                        .filter(|n| n.bounds.is_some_and(|b| b.x0 >= 220.0))
                        .filter_map(|n| n.bounds.map(|b| (label_of(&n), b)))
                        .collect();
                    report.check_row_aligned("compose.action_bar.row", &bar_btns, 1.5, 1.5);
                } else {
                    report.record(
                        "alignment",
                        "compose.action_bar.row",
                        false,
                        "Send button not found in compose action bar",
                    );
                }

                // Check floating autocomplete does NOT push Subject input down!
                let subject_before = semantic
                    .find_exact(Some(Role::TextInput), &text("mail-subject"))
                    .and_then(|n| n.bounds);
                if let Some(to_pos) = semantic
                    .find_exact(Some(Role::TextInput), &text("mail-to"))
                    .and_then(|n| n.center())
                {
                    send_click(harness, to_pos, &ts);
                    type_chars(harness, "lin", &ts);
                    wait_until(harness, Duration::from_secs(2), |h| {
                        semantic.ingest_from(h);
                        semantic.has_text("lin@gandesktop.org")
                    });
                    capture_checkpoint(
                        "07b-compose-autocomplete",
                        harness,
                        &mut semantic,
                        capture,
                        &artifacts,
                    )?;
                    let subject_after = semantic
                        .find_exact(Some(Role::TextInput), &text("mail-subject"))
                        .and_then(|n| n.bounds);
                    report.check_no_shock(
                        "compose.autocomplete_no_form_jump",
                        subject_before,
                        subject_after,
                        1.0,
                        1.0,
                    );

                    // Pressing Esc inside an input must NOT exit the composer immediately.
                    send_key(
                        harness,
                        KeyEvent::named(NamedKey::Escape, PhysicalKey::Code(KeyCode::Escape)),
                        Modifiers::NONE,
                        &ts,
                    );
                    semantic.ingest_from(harness);
                    let stayed_in_compose = mail.draft.visible.get_untracked();
                    report.record(
                        "logic",
                        "compose.esc_in_input_does_not_eject",
                        stayed_in_compose,
                        if stayed_in_compose {
                            "Esc inside recipient field dismissed suggestions / stayed in composer"
                        } else {
                            "Esc inside recipient field unexpectedly closed composer"
                        },
                    );
                } else {
                    report.record(
                        "no-shock",
                        "compose.autocomplete_no_form_jump",
                        false,
                        "Recipient input not found in composer",
                    );
                }

                // Return to inbox cleanly via toolbar button click.
                if let Some(back_pos) = semantic
                    .find_exact(Some(Role::Button), &text("mail-compose-back-inbox"))
                    .and_then(|n| n.center())
                {
                    send_click(harness, back_pos, &ts);
                } else {
                    mail.show_inbox();
                    pump_frames(harness);
                }
                semantic.ingest_from(harness);
            }

            // --- Pillar 1: Unified Inbox & Clearing Search Stays in Unified ---
            if let Some(unified_pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-unified"))
                .or_else(|| semantic.find_contains(None, &text("mail-unified")))
                .and_then(|n| n.center())
            {
                send_click(harness, unified_pos, &ts);
                wait_until(harness, Duration::from_secs(2), |h| {
                    semantic.ingest_from(h);
                    semantic.has_text("发布流水线变更通知")
                });
                capture_checkpoint(
                    "08-unified-search",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
                if let Some(search_box) = semantic
                    .find_contains(Some(Role::TextInput), &text("mail-search-phrase"))
                    .and_then(|n| n.center())
                {
                    send_click(harness, search_box, &ts);
                    type_chars(harness, "Q", &ts);
                    send_key(
                        harness,
                        KeyEvent::named(NamedKey::Backspace, PhysicalKey::Code(KeyCode::Backspace)),
                        Modifiers::NONE,
                        &ts,
                    );
                    semantic.ingest_from(harness);
                    let still_unified = mail.search.is_unified();
                    report.record(
                        "logic",
                        "unified.clearing_search_stays_in_unified",
                        still_unified,
                        if still_unified {
                            "Clearing search text kept user in Unified Inbox"
                        } else {
                            "Clearing search text ejected user out of Unified Inbox"
                        },
                    );
                } else {
                    report.record(
                        "logic",
                        "unified.clearing_search_stays_in_unified",
                        false,
                        "Unified search box not found",
                    );
                }
                if let Some(inbox_pos) = semantic
                    .find_exact(Some(Role::Button), &text("mail-folder"))
                    .and_then(|n| n.center())
                {
                    send_click(harness, inbox_pos, &ts);
                    semantic.ingest_from(harness);
                }
            }

            // --- Pillar 1, 2, 3: Settings Subpages via Real App Menu Click ---
            if let Some(menu_pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-app-menu"))
                .and_then(|n| n.center())
            {
                send_click(harness, menu_pos, &ts);
                semantic.ingest_from(harness);
                if let Some(settings_item) = semantic
                    .find_exact(Some(Role::MenuItem), &text("mail-settings-title"))
                    .or_else(|| semantic.find_contains(None, &text("mail-settings-title")))
                    .and_then(|n| n.center())
                {
                    send_click(harness, settings_item, &ts);
                    wait_until(harness, Duration::from_secs(2), |h| {
                        semantic.ingest_from(h);
                        semantic.has_text(&text("mail-settings-saved-auto"))
                    });
                }
            }

            let settings_footer = semantic
                .find_contains(None, &text("mail-settings-saved-auto"))
                .and_then(|n| n.bounds);
            if let (Some(fb), Some(sf)) = (footer_before, settings_footer) {
                report.check_y_aligned(
                    "settings.footer_vertical_parity",
                    "inbox.footer.cy",
                    fb.cy(),
                    "settings.footer.cy",
                    sf.cy(),
                    2.0,
                );
            }

            // Visit Reading settings.
            if let Some(pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-settings-reading"))
                .and_then(|n| n.center())
            {
                send_click(harness, pos, &ts);
                semantic.ingest_from(harness);
                capture_checkpoint(
                    "09-settings-reading",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
            }

            // Visit Accounts settings — check NO duplicate heading!
            if let Some(pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-accounts-title"))
                .and_then(|n| n.center())
            {
                send_click(harness, pos, &ts);
                pump_frames(harness);
                semantic.ingest_from(harness);
                capture_checkpoint(
                    "09b-settings-accounts",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
                let heading_count =
                    semantic.count_role_text(Role::Heading, &text("mail-accounts-title"));
                report.record(
                    "alignment",
                    "settings.accounts.no_duplicate_heading",
                    heading_count == 0,
                    format!(
                        "Heading '{}' count={heading_count} (expected 0; toolbar breadcrumb carries title)",
                        text("mail-accounts-title")
                    ),
                );
            }

            // Visit OpenPGP Security settings.
            if let Some(pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-crypto-keys"))
                .and_then(|n| n.center())
            {
                send_click(harness, pos, &ts);
                pump_frames(harness);
                semantic.ingest_from(harness);
                capture_checkpoint(
                    "09c-settings-security",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
            }

            // Visit Local Rules settings.
            if let Some(pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-settings-tab-local-rules"))
                .and_then(|n| n.center())
            {
                send_click(harness, pos, &ts);
                pump_frames(harness);
                semantic.ingest_from(harness);
                capture_checkpoint(
                    "09d-settings-organize",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
            }

            // Visit Storage & Offline settings.
            if let Some(pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-settings-tab-storage"))
                .and_then(|n| n.center())
            {
                send_click(harness, pos, &ts);
                pump_frames(harness);
                semantic.ingest_from(harness);
                let storage_controls = collect_bounds(&semantic.interactive_nodes());
                report.check_no_overlap_or_horizontal_clip(
                    "settings.storage.bounds",
                    f64::from(WIDE_WIDTH),
                    &storage_controls,
                );
                capture_checkpoint(
                    "09e-settings-storage",
                    harness,
                    &mut semantic,
                    capture,
                    &artifacts,
                )?;
            }

            // Leave Settings via real Back button click.
            if let Some(back) = semantic
                .find_exact(Some(Role::Button), &text("mail-subpage-back"))
                .and_then(|n| n.center())
            {
                send_click(harness, back, &ts);
                semantic.ingest_from(harness);
            }

            // --- Pillar 1 & 2: Meeting Invitation Card (MIME handoff), Contacts, Help ---
            if let Some(invite_pos) = semantic
                .find_contains(Some(Role::ListItem), "周会设计同步会议")
                .or_else(|| semantic.find_contains(None, "周会设计同步会议"))
                .and_then(|n| n.center())
            {
                send_click(harness, invite_pos, &ts);
                let _ = wait_until(harness, Duration::from_secs(3), |h| {
                    semantic.ingest_from(h);
                    semantic
                        .find_exact(Some(Role::Button), &text("mail-meeting-accept"))
                        .is_some()
                        && semantic
                            .find_exact(Some(Role::Button), &text("mail-calendar-open"))
                            .is_some()
                });
                semantic.ingest_from(harness);
                let invite_actions = [
                    text("mail-meeting-accept"),
                    text("mail-meeting-tentative"),
                    text("mail-meeting-decline"),
                    text("mail-calendar-open"),
                    text("mail-calendar-save"),
                ];
                let action_bounds: Vec<(String, Bounds)> = invite_actions
                    .iter()
                    .filter_map(|label| {
                        semantic
                            .find_exact(Some(Role::Button), label)
                            .and_then(|n| n.bounds.map(|b| (label.clone(), b)))
                    })
                    .collect();
                report.record(
                    "logic",
                    "invitation.actions_present",
                    action_bounds.len() == invite_actions.len(),
                    format!(
                        "{}/{} invitation footer buttons present (no local-calendar input)",
                        action_bounds.len(),
                        invite_actions.len()
                    ),
                );
                report.check_row_aligned("invitation.footer_row", &action_bounds, 1.5, 1.5);
                report.check_no_overlap_or_clip(
                    "invitation.footer_bounds",
                    f64::from(WIDE_WIDTH),
                    f64::from(WIDE_HEIGHT),
                    &action_bounds,
                );
                capture_checkpoint("10-invitation", harness, &mut semantic, capture, &artifacts)?;
                // Return to the security notice message so downstream checks match prior state.
                if let Some(sec_pos) = semantic
                    .find_contains(Some(Role::ListItem), "账户安全提醒")
                    .or_else(|| semantic.find_contains(None, "账户安全提醒"))
                    .and_then(|n| n.center())
                {
                    send_click(harness, sec_pos, &ts);
                    semantic.ingest_from(harness);
                }
            }

            if let Some(contacts_pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-contacts"))
                .and_then(|n| n.center())
            {
                send_click(harness, contacts_pos, &ts);
                semantic.ingest_from(harness);
                let contacts_footer = semantic.footer_anchor(f64::from(WIDE_HEIGHT));
                if let (Some(fb), Some(cf)) = (footer_before, contacts_footer) {
                    report.check_y_aligned(
                        "contacts.footer_no_jump",
                        "inbox.footer.cy",
                        fb.cy(),
                        "contacts.footer.cy",
                        cf.cy(),
                        2.0,
                    );
                }
                let search_b = semantic
                    .find_contains(Some(Role::TextInput), &text("mail-contacts-search"))
                    .and_then(|n| n.bounds);
                let new_btn_b = semantic
                    .find_exact(Some(Role::Button), &text("mail-contacts-new-person"))
                    .and_then(|n| n.bounds);
                if let (Some(sb), Some(nb)) = (search_b, new_btn_b) {
                    report.check_y_aligned(
                        "contacts.toolbar_row_aligned",
                        "contacts.search.cy",
                        sb.cy(),
                        "contacts.new.cy",
                        nb.cy(),
                        2.0,
                    );
                }
                let detail_ready = semantic
                    .find_exact(Some(Role::Button), &text("mail-contacts-compose"))
                    .is_some()
                    && semantic
                        .find_exact(Some(Role::Button), &text("mail-contacts-edit"))
                        .is_some()
                    && semantic
                        .find_exact(Some(Role::Button), &text("mail-contacts-copy"))
                        .is_some();
                report.record(
                    "logic",
                    "contacts.master_detail_ready",
                    detail_ready,
                    if detail_ready {
                        "Master-detail inspector displays compose, edit, and copy controls"
                    } else {
                        "Missing compose/edit/copy controls in contact detail inspector"
                    },
                );
                let contacts_interactive = collect_bounds(&semantic.interactive_nodes());
                report.check_no_overlap_or_clip(
                    "contacts.wide.interactive_bounds",
                    f64::from(WIDE_WIDTH),
                    f64::from(WIDE_HEIGHT),
                    &contacts_interactive,
                );
                capture_checkpoint("10b-contacts", harness, &mut semantic, capture, &artifacts)?;
                if let Some(lin_pos) = semantic
                    .find_contains(Some(Role::Button), "Lin Wei")
                    .and_then(|n| n.center())
                {
                    send_click(harness, lin_pos, &ts);
                    semantic.ingest_from(harness);
                    let switched = semantic
                        .find_exact(Some(Role::Heading), "Lin Wei")
                        .is_some();
                    report.record(
                        "logic",
                        "contacts.select_updates_detail",
                        switched,
                        if switched {
                            "Selecting Lin Wei updated detail inspector heading"
                        } else {
                            "Detail inspector did not switch to Lin Wei"
                        },
                    );
                }
                if let Some(back) = semantic
                    .find_exact(Some(Role::Button), &text("mail-subpage-back"))
                    .and_then(|n| n.center())
                {
                    send_click(harness, back, &ts);
                    semantic.ingest_from(harness);
                }
            }

            send_key(
                harness,
                KeyEvent::named(NamedKey::F1, PhysicalKey::Code(KeyCode::F1)),
                Modifiers::NONE,
                &ts,
            );
            semantic.ingest_from(harness);
            let help_footer = semantic.footer_anchor(f64::from(WIDE_HEIGHT));
            if let (Some(fb), Some(hf)) = (footer_before, help_footer) {
                report.check_y_aligned(
                    "help.footer_no_jump",
                    "inbox.footer.cy",
                    fb.cy(),
                    "help.footer.cy",
                    hf.cy(),
                    2.0,
                );
            }
            capture_checkpoint("10c-help", harness, &mut semantic, capture, &artifacts)?;
            if let Some(back) = semantic
                .find_exact(Some(Role::Button), &text("mail-subpage-back"))
                .and_then(|n| n.center())
            {
                send_click(harness, back, &ts);
                semantic.ingest_from(harness);
            }

            // --- Pillar 4: Smooth Motion & Sidebar Collapse Animation Check (live in-session) ---
            let _ = mail.ui.display.update(Update::Animations(Some(true)));
            pump_frames(harness);
            semantic.ingest_from(harness);
            let switcher_before = semantic
                .find_contains(Some(Role::Button), &text("mail-account-switch"))
                .and_then(|n| n.bounds);
            let toggle = semantic
                .find_exact(Some(Role::Button), &text("mail-sidebar-toggle"))
                .context("motion suite: sidebar toggle missing")?;
            let mut samples = Vec::new();
            if let Some(b) = toggle.bounds {
                samples.push(b.x0);
            }
            if let Some(pos) = toggle.center() {
                send_click_no_pump(harness, pos, &ts);
                for _ in 0..14 {
                    step_frame(harness, 16);
                    semantic.ingest_from(harness);
                    if let Some(b) = semantic
                        .find_exact(Some(Role::Button), &text("mail-sidebar-toggle"))
                        .and_then(|n| n.bounds)
                    {
                        samples.push(b.x0);
                    }
                }
            }
            report.check_animation_smooth("motion.sidebar_collapse_smooth", &samples);
            let switcher_after = semantic
                .find_contains(Some(Role::Button), &text("mail-account-switch"))
                .and_then(|n| n.bounds);
            if let (Some(sb), Some(sa)) = (switcher_before, switcher_after) {
                let dh = (sa.height() - sb.height()).abs();
                report.record(
                    "no-shock",
                    "sidebar.account_switcher_fixed_height",
                    dh <= 0.5,
                    format!(
                        "Δh={dh:.1}px (expanded={:.1}px, collapsed={:.1}px)",
                        sb.height(),
                        sa.height()
                    ),
                );
            }
            let rail_btns: Vec<(String, Bounds)> = semantic
                .resolved_live_nodes()
                .into_iter()
                .filter(|n| {
                    n.role == Role::Button && n.bounds.is_some_and(|b| b.x0 < 56.0 && b.y0 >= 48.0)
                })
                .filter_map(|n| n.bounds.map(|b| (label_of(&n), b)))
                .collect();
            report.check_no_overlap_or_clip(
                "sidebar.collapsed_rail.no_icon_clip",
                56.0,
                f64::from(WIDE_HEIGHT),
                &rail_btns,
            );
            let rail_center_drift = rail_btns
                .iter()
                .map(|(_, b)| (b.cx() - 28.0).abs())
                .fold(0.0_f64, f64::max);
            report.record(
                "alignment",
                "sidebar.collapsed_rail.icons_centered",
                !rail_btns.is_empty() && rail_center_drift <= 1.5,
                format!(
                    "{} rail buttons checked, max |cx - 28.0| = {rail_center_drift:.1}px (tol=1.5)",
                    rail_btns.len()
                ),
            );
            if let (Some(contacts_b), Some(fb)) = (
                semantic
                    .find_exact(Some(Role::Button), &text("mail-contacts"))
                    .and_then(|n| n.bounds),
                semantic.footer_anchor(f64::from(WIDE_HEIGHT)),
            ) {
                report.check_y_aligned(
                    "sidebar.collapsed_rail.contacts_aligned_with_status_bar",
                    "footer.contacts.cy",
                    contacts_b.cy(),
                    "footer.status.cy",
                    fb.cy(),
                    1.5,
                );
            }
            capture_checkpoint(
                "05-sidebar-collapsed",
                harness,
                &mut semantic,
                capture,
                &artifacts,
            )?;
            // Expand sidebar back before Light Theme & Responsive checks.
            if let Some(pos) = semantic
                .find_exact(Some(Role::Button), &text("mail-sidebar-toggle"))
                .and_then(|n| n.center())
            {
                send_click(harness, pos, &ts);
                semantic.ingest_from(harness);
            }
            let _ = mail.ui.display.update(Update::Animations(Some(false)));
            pump_frames(harness);

            // --- Live Light Theme Hot-Reload Check ---
            let light = gds::appearance::theme::Appearance {
                mode: gds::appearance::theme::ModePreference::Light,
                ..Default::default()
            };
            let _ = mail.ui.display.update(Update::Appearance(light));
            pump_frames(harness);
            semantic.ingest_from(harness);
            capture_checkpoint(
                "11-light-theme",
                harness,
                &mut semantic,
                capture,
                &artifacts,
            )?;

            // Restore Dark theme for Responsive Compact & Micro checks.
            let dark = gds::appearance::theme::Appearance {
                mode: gds::appearance::theme::ModePreference::Dark,
                ..Default::default()
            };
            let _ = mail.ui.display.update(Update::Appearance(dark));
            pump_frames(harness);

            // Responsive Compact & Micro viewports.
            resize_window(harness, COMPACT_WIDTH, COMPACT_HEIGHT);
            semantic.ingest_from(harness);
            let compact_toolbar = collect_bounds(&semantic.buttons_in_band(0.0, 48.0));
            report.check_no_overlap_or_clip(
                "responsive.compact.toolbar_bounds",
                f64::from(COMPACT_WIDTH),
                f64::from(COMPACT_HEIGHT),
                &compact_toolbar,
            );
            capture_checkpoint(
                "11a-compact-width",
                harness,
                &mut semantic,
                capture,
                &artifacts,
            )?;

            resize_window(harness, MICRO_WIDTH, MICRO_HEIGHT);
            semantic.ingest_from(harness);
            let micro_toolbar = collect_bounds(&semantic.buttons_in_band(0.0, 48.0));
            report.check_row_aligned("responsive.micro.toolbar_row", &micro_toolbar, 1.5, 1.5);
            report.check_no_overlap_or_clip(
                "responsive.micro.toolbar_bounds",
                f64::from(MICRO_WIDTH),
                f64::from(MICRO_HEIGHT),
                &micro_toolbar,
            );
            // Verify micro scrolling sidebar rail icons fit cleanly inside the rail without slicing.
            let micro_rail_icons: Vec<(String, Bounds)> = semantic
                .resolved_live_nodes()
                .into_iter()
                .filter(|n| {
                    n.role == Role::Image
                        && n.bounds.is_some_and(|b| {
                            b.x0 < 56.0 && b.y0 >= 92.0 && b.y1 <= f64::from(MICRO_HEIGHT) - 32.0
                        })
                })
                .filter_map(|n| n.bounds.map(|b| (label_of(&n), b)))
                .collect();
            let min_rail_icon_w = micro_rail_icons
                .iter()
                .map(|(_, b)| b.width())
                .fold(f64::INFINITY, f64::min);
            let micro_rail_center_drift = micro_rail_icons
                .iter()
                .map(|(_, b)| (b.cx() - 28.0).abs())
                .fold(0.0_f64, f64::max);
            report.record(
                "bounds",
                "responsive.micro.rail_icons_unclipped",
                !micro_rail_icons.is_empty() && min_rail_icon_w >= 17.0,
                format!(
                    "{} rail icons checked, min_w={min_rail_icon_w:.1}px (expected >=17.0px)",
                    micro_rail_icons.len()
                ),
            );
            report.record(
                "alignment",
                "responsive.micro.rail_icons_centered",
                !micro_rail_icons.is_empty() && micro_rail_center_drift <= 1.5,
                format!(
                    "{} scrolling rail icons checked, max |cx - 28.0| = {micro_rail_center_drift:.1}px (tol=1.5)",
                    micro_rail_icons.len()
                ),
            );
            capture_checkpoint(
                "11b-micro-width",
                harness,
                &mut semantic,
                capture,
                &artifacts,
            )?;

            Ok(())
        },
    )?;

    report.write_and_finalize(&artifacts, strict)?;
    fs::write(artifacts.join("driven-passed.txt"), "passed\n")?;
    Ok(())
}

pub(super) fn run_gallery(common: &Rc<ProcessResources>, hub: Arc<Hub>) -> Result<()> {
    run_driven(common, hub, false)
}

#[cfg(test)]
mod tests {
    use super::super::driver::send_hover;
    use super::*;
    use zgui::geom::{CssPx, Point};
    use zgui::platform::{CursorStyle, SurfaceEvent};
    use zgui::prelude::Set;
    use zgui::vocab::{PointerAction, PointerButton, PointerEvent, Timestamp};

    fn hover_press_release(
        harness: &mut zgui_platform_headless::Harness<Box<dyn zgui::platform::AppHandler>>,
        pos: Point<CssPx, zgui::geom::Css>,
        hover_ms: u64,
        ts: &Cell<u64>,
    ) {
        let t0 = Timestamp::from_origin(Duration::from_millis(ts.get()));
        ts.set(ts.get() + 16);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(pos),
            modifiers: Modifiers::NONE,
            timestamp: t0,
        });
        harness.pump();

        let mut elapsed = 0_u64;
        while elapsed < hover_ms {
            let step = (hover_ms - elapsed).min(16);
            step_frame(harness, step);
            elapsed += step;
        }

        let t1 = Timestamp::from_origin(Duration::from_millis(ts.get()));
        ts.set(ts.get() + 16);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: t1,
        });
        harness.pump();
        step_frame(harness, 16);

        let jitter = Point::new(CssPx(pos.x.0 + 1.0), CssPx(pos.y.0 + 1.0));
        let t2 = Timestamp::from_origin(Duration::from_millis(ts.get()));
        ts.set(ts.get() + 16);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(jitter).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: t2,
        });
        harness.pump();

        // Step frame-by-frame while the pointer stays over the replaced/hidden region so any
        // mid-flight hover/active CSS transition cancellation and rehit restyle executes.
        for frame in 0..35 {
            step_frame(harness, 16);
            if frame == 10 || frame == 25 {
                let moved = Point::new(CssPx(pos.x.0 + 2.0), CssPx(pos.y.0 + 2.0));
                let tm = Timestamp::from_origin(Duration::from_millis(ts.get()));
                ts.set(ts.get() + 16);
                harness.deliver_to_first(SurfaceEvent::Pointer {
                    action: PointerAction::Moved,
                    event: PointerEvent::mouse(moved),
                    modifiers: Modifiers::NONE,
                    timestamp: tm,
                });
                harness.pump();
            }
        }
    }

    #[test]
    fn select_mail_and_reader_icon_buttons_survive_animated_hover_click_hide() -> Result<()> {
        let common = Rc::new(ProcessResources::new(false, None)?);
        let hub = Arc::new(Hub::new(common.supervisor.scope()));
        let seeded = fixtures::seed()?;

        let result = run_headless_mail(
            MailLaunch {
                width: WIDE_WIDTH,
                height: WIDE_HEIGHT,
                language: Language::Chinese,
                palette: Palette::Dark,
                animations_enabled: true,
                account: seeded.primary.clone(),
            },
            &common,
            hub.clone(),
            |session| {
                let HeadlessMail {
                    harness,
                    mail,
                    registry,
                } = session;
                let capture = registry.primary();
                let ts = Cell::new(100_u64);
                let mut semantic = SemanticStore::default();

                ensure!(
                    wait_until(harness, Duration::from_secs(5), |h| {
                        semantic.ingest_from(h);
                        capture.borrow().frames() > 0
                            && semantic.has_text("Q4 产品路线图与界面评审")
                    }),
                    "seeded inbox did not render"
                );

                // 1. Repeatedly enter and exit multi-select across hover/tooltip timing windows.
                for hover_ms in [0_u64, 16, 50, 200, 380, 400, 420, 500, 800] {
                    semantic.ingest_from(harness);
                    let pos = semantic
                        .find_exact(Some(Role::Button), &text("mail-org-select"))
                        .and_then(|n| n.center())
                        .with_context(|| {
                            format!("select button missing before cycle hover_ms={hover_ms}")
                        })?;

                    hover_press_release(harness, pos, hover_ms, &ts);
                    semantic.ingest_from(harness);
                    ensure!(
                        semantic
                            .find_exact(Some(Role::Button), &text("mail-batch-done"))
                            .is_some(),
                        "multi-select header did not appear (hover_ms={hover_ms})"
                    );

                    if let Some(row) = semantic
                        .find_contains(Some(Role::ListBoxOption), "Q4 产品路线图与界面评审")
                        .and_then(|n| n.center())
                    {
                        send_hover(harness, row, &ts);
                        send_click(harness, row, &ts);
                    }
                    semantic.ingest_from(harness);
                    let done_pos = semantic
                        .find_exact(Some(Role::Button), &text("mail-batch-done"))
                        .and_then(|n| n.center())
                        .context("done button missing in multi-select header")?;
                    hover_press_release(harness, done_pos, 450, &ts);
                    semantic.ingest_from(harness);
                    ensure!(
                        semantic
                            .find_exact(Some(Role::Button), &text("mail-org-select"))
                            .is_some(),
                        "normal folder header did not return after done (hover_ms={hover_ms})"
                    );
                }

                // 2. Also exercise IconButtons inside display:none-toggled reader pane ("转发" /
                // "全部回复") whose click hides `.mail-document-pane` via `mail-hidden` while a
                // hover/active transition is mid-flight.
                for key in ["mail-forward", "mail-reply-all"] {
                    semantic.ingest_from(harness);
                    let pos = semantic
                        .find_exact(Some(Role::Button), &text(key))
                        .and_then(|n| n.center())
                        .with_context(|| format!("reader icon button {key} missing"))?;
                    hover_press_release(harness, pos, 0, &ts);
                    ensure!(
                        mail.draft.visible.get_untracked(),
                        "clicking {key} did not open compose"
                    );
                    mail.draft.visible.set(false);
                    pump_frames(harness);
                }

                Ok(())
            },
        );

        hub.stop();
        common.supervisor.scope().cancel();
        result
    }

    #[test]
    fn original_body_updates_window_cursor_for_interactive_html_elements() -> Result<()> {
        let common = Rc::new(ProcessResources::new(false, None)?);
        let hub = Arc::new(Hub::new(common.supervisor.scope()));
        let seeded = fixtures::seed()?;

        let result = run_headless_mail(
            MailLaunch {
                width: WIDE_WIDTH,
                height: WIDE_HEIGHT,
                language: Language::Chinese,
                palette: Palette::Dark,
                animations_enabled: false,
                account: seeded.primary.clone(),
            },
            &common,
            hub.clone(),
            |session| {
                let HeadlessMail {
                    harness, registry, ..
                } = session;
                let capture = registry.primary();
                let ts = Cell::new(100_u64);
                let mut semantic = SemanticStore::default();
                let rendering_label = text("mail-rendering");
                let original_label = text("mail-original");

                ensure!(
                    wait_until(harness, Duration::from_secs(5), |h| {
                        semantic.ingest_from(h);
                        capture.borrow().frames() > 0
                            && semantic.has_text("Q4 产品路线图与界面评审")
                            && semantic
                                .find_exact(Some(Role::Document), &original_label)
                                .and_then(|n| n.bounds)
                                .is_some()
                            && !semantic.has_text(&rendering_label)
                    }),
                    "seeded HTML original body did not finish rendering"
                );

                let doc = semantic
                    .find_exact(Some(Role::Document), &original_label)
                    .and_then(|n| n.bounds)
                    .context("original body document bounds missing")?;

                let current_cursor =
                    |h: &zgui_platform_headless::Harness<Box<dyn zgui::platform::AppHandler>>| {
                        h.platform()
                            .offscreens()
                            .first()
                            .and_then(|o| o.last_cursor())
                    };
                let effective_cursor =
                    |h: &zgui_platform_headless::Harness<Box<dyn zgui::platform::AppHandler>>| {
                        current_cursor(h).unwrap_or(CursorStyle::Default)
                    };
                let move_to = |h: &mut zgui_platform_headless::Harness<
                    Box<dyn zgui::platform::AppHandler>,
                >,
                               x: f32,
                               y: f32| {
                    let now = Timestamp::from_origin(Duration::from_millis(ts.get()));
                    ts.set(ts.get() + 16);
                    h.deliver_to_first(SurfaceEvent::Pointer {
                        action: PointerAction::Moved,
                        event: PointerEvent::mouse(Point::new(CssPx(x), CssPx(y))),
                        modifiers: Modifiers::NONE,
                        timestamp: now,
                    });
                    h.pump();
                };

                // 1. Blank top-left padding of the HTML body keeps the default cursor.
                let blank_x = (doc.x0 + 8.0) as f32;
                let blank_y = (doc.y0 + 8.0) as f32;
                move_to(harness, blank_x, blank_y);
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        effective_cursor(h) == CursorStyle::Default
                    }),
                    "expected default cursor over blank HTML padding, got {:?}",
                    current_cursor(harness)
                );

                // 2. Scan down through the centered HTML card (headline, paragraph, table, CTA link)
                // and verify the window cursor updates to Text over copy and Pointer over `<a href>`.
                let card_left = doc.x0 + ((doc.width() - 600.0).max(0.0) / 2.0) + 24.0;
                let sample_x = (card_left + 72.0) as f32;
                let mut text_pos = None;
                let mut pointer_pos = None;
                let mut dy = 40.0_f64;
                while doc.y0 + dy < doc.y1 - 12.0 && dy <= 420.0 {
                    let y = (doc.y0 + dy) as f32;
                    move_to(harness, sample_x, y);
                    // Wait briefly for the async Blitz worker to reply without moving the pointer again.
                    wait_until(harness, Duration::from_millis(120), |h| {
                        matches!(
                            current_cursor(h),
                            Some(CursorStyle::Text | CursorStyle::Pointer)
                        )
                    });
                    match current_cursor(harness) {
                        Some(CursorStyle::Text) if text_pos.is_none() => {
                            text_pos = Some((sample_x, y));
                        }
                        Some(CursorStyle::Pointer) if pointer_pos.is_none() => {
                            pointer_pos = Some((sample_x, y));
                        }
                        _ => {}
                    }
                    if text_pos.is_some() && pointer_pos.is_some() {
                        break;
                    }
                    dy += 14.0;
                }

                let (tx, ty) = text_pos.context("never observed Text cursor over HTML text")?;
                let (px, py) =
                    pointer_pos.context("never observed Pointer cursor over HTML <a href> CTA")?;

                // 3. Verify explicit round-trip transitions without extra pointer jiggling:
                // blank (Default) -> CTA link (Pointer) -> text (Text) -> blank (Default).
                move_to(harness, blank_x, blank_y);
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        current_cursor(h) == Some(CursorStyle::Default)
                    }),
                    "cursor did not return to Default over blank HTML padding: {:?}",
                    current_cursor(harness)
                );

                move_to(harness, px, py);
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        current_cursor(h) == Some(CursorStyle::Pointer)
                    }),
                    "cursor did not switch to Pointer over HTML CTA link: {:?}",
                    current_cursor(harness)
                );

                move_to(harness, tx, ty);
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        current_cursor(h) == Some(CursorStyle::Text)
                    }),
                    "cursor did not switch to Text over HTML paragraph: {:?}",
                    current_cursor(harness)
                );

                move_to(harness, blank_x, blank_y);
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        current_cursor(h) == Some(CursorStyle::Default)
                    }),
                    "cursor did not reset to Default when returning to blank area: {:?}",
                    current_cursor(harness)
                );

                // 4. Moving from a link inside `.mail-webview` directly outside the webview
                // triggers `pointer_leave` and resets the cursor without getting stuck on Pointer.
                move_to(harness, px, py);
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        current_cursor(h) == Some(CursorStyle::Pointer)
                    }),
                    "cursor did not switch to Pointer before leave check: {:?}",
                    current_cursor(harness)
                );
                move_to(
                    harness,
                    (doc.x0 + 8.0) as f32,
                    (doc.y0 - 16.0).max(8.0) as f32,
                );
                ensure!(
                    wait_until(harness, Duration::from_secs(2), |h| {
                        current_cursor(h) == Some(CursorStyle::Default)
                    }),
                    "cursor did not reset to Default after leaving webview: {:?}",
                    current_cursor(harness)
                );

                Ok(())
            },
        );

        hub.stop();
        common.supervisor.scope().cancel();
        result
    }

    #[test]
    fn original_body_never_oscillates_across_scrollbar_and_media_breakpoints() -> Result<()> {
        use crate::features::render::{CanvasTheme, Options};
        use crate::widgets::original_body::{Actions, OriginalBodyProps, ViewState};
        use zgui::app::app;
        use zgui::platform::PlatformError;
        use zgui::prelude::*;
        use zgui::reactive::UnsyncCallback;

        let cases: [(&str, f64, &str, &[f32]); 3] = [
            (
                "media_600_padding_near_scrollport_height",
                1.0,
                concat!(
                    "Content-Type: text/html; charset=utf-8\r\n\r\n",
                    "<!DOCTYPE html><html lang='zh'><head><style>",
                    ".mdv2rw { padding: 20px 20px; }",
                    "@media screen and (min-width: 600px) { .mdv2rw { padding: 40px 40px; } }",
                    "</style></head><body style='margin:0;padding:0;' bgcolor='#FFFFFF'>",
                    "<table width='100%' height='100%' style='min-width:348px;' border='0' cellspacing='0' cellpadding='0'>",
                    "<tr align='center'><td>",
                    "<table border='0' cellspacing='0' cellpadding='0' style='max-width:516px;min-width:220px;'>",
                    "<tr><td><div style='border:1px solid #dadce0;' class='mdv2rw'>",
                    "<div style='height:380px;background:#f8fafc'>Card body</div>",
                    "</div></td></tr></table></td></tr></table></body></html>"
                ),
                &[
                    680.0, 665.0, 660.0, 655.0, 650.0, 645.0, 620.0, 560.0, 440.0, 680.0,
                ],
            ),
            (
                "wide_600_table_1x",
                1.0,
                concat!(
                    "Content-Type: text/html; charset=utf-8\r\n\r\n",
                    "<!doctype html><html><body style='margin:0;padding:0;background:#ffffff;color:#111111'>",
                    "<table width='600' cellspacing='0' cellpadding='0' style='width:600px;background:#ffffff;color:#111111'>",
                    "<tr><td style='padding:24px;height:700px;vertical-align:top'><h1>Wide 600px</h1></td></tr>",
                    "</table></body></html>"
                ),
                &[700.0, 665.0, 645.0, 520.0, 380.0, 700.0],
            ),
            (
                "wide_600_table_hidpi_15x",
                1.5,
                concat!(
                    "Content-Type: text/html; charset=utf-8\r\n\r\n",
                    "<!doctype html><html><body style='margin:0;padding:0;background:#ffffff;color:#111111'>",
                    "<table width='600' cellspacing='0' cellpadding='0' style='width:600px;background:#ffffff;color:#111111'>",
                    "<tr><td style='padding:24px;height:700px;vertical-align:top'><h1>HiDPI 1.5x 600px</h1></td></tr>",
                    "</table></body></html>"
                ),
                &[700.0, 665.0, 520.0, 380.0, 700.0],
            ),
        ];

        for (name, scale, raw_str, widths) in cases {
            let common = Rc::new(ProcessResources::new(false, None)?);
            let registry = super::super::capture::CaptureRegistry::default();
            let reg_clone = registry.clone();
            let common_ctx = Rc::clone(&common);
            let raw: Arc<[u8]> = Arc::from(raw_str.as_bytes());
            let scenario_err: Rc<std::cell::RefCell<Option<anyhow::Error>>> =
                Rc::new(std::cell::RefCell::new(None));
            let scenario_err_out = Rc::clone(&scenario_err);

            let handler = app()
                .with_size(720.0, 600.0)
                .with_renderer(super::super::capture::renderer_factory(registry))
                .with_context(move || {
                    let gds = common_ctx.install_gds();
                    gds.appearance().motion().set_enabled(false);
                })
                .into_handler(move || {
                    let _ = gds::app::Gds::current().appearance().install_window_sheet();
                    crate::pages::mailbox::styles::install();
                    let scroll_host = NodeRef::new();
                    let width_probe = NodeRef::new();
                    let doc_scroll = scroll_host.observe_scroll();
                    let viewport_width = move || {
                        let w = doc_scroll.get().scrollport.width.0;
                        (w >= 1.0).then(|| {
                            let css = crate::widgets::original_body::css_px_floor(
                                w,
                                scroll_host.scale().max(1.0),
                            );
                            format!("{css:.2}px")
                        })
                    };
                    let zoom = RwSignal::new(100_u16);
                    let theme = Signal::stored_local(CanvasTheme {
                        dark: true,
                        background: [0x1c, 0x22, 0x1e],
                        foreground: [0xe6, 0xeb, 0xe8],
                        link: [0x8a, 0xb4, 0xf8],
                    });
                    let actions = Actions {
                        open_link: UnsyncCallback::new(|_| {}),
                        copy: UnsyncCallback::new(|_| {}),
                        adjust_zoom: UnsyncCallback::new(|_| {}),
                        failed: UnsyncCallback::new(|e| panic!("unexpected render failure: {e}")),
                    };
                    view! {
                        column(class = "mail-document-pane", style:height = "100%") {
                            column(
                                class = "mail-document-scroll",
                                node_ref = scroll_host,
                                on:wheel = move |ev: &mut EventCx<'_, events::Wheel>| {
                                    crate::widgets::original_body::handle_shift_wheel(scroll_host, ev);
                                },
                            ) {
                                column(
                                    class = "mail-document",
                                    class:mail-document-scrollable = move || doc_scroll.get().scrollport.width.0 >= 1.0,
                                ) {
                                    column(class = "mail-document-pinned", style:width = viewport_width) {
                                        box(style:height = "140px", style:flex = "none") {}
                                    }
                                    box(class = "mail-reading-well mail-reading-ruler", style:width = viewport_width) {
                                        box(class = "mail-paper-sheet mail-reading-ruler-sheet") {
                                            box(class = "mail-reading-ruler-inner", node_ref = width_probe) {}
                                        }
                                    }
                                    box(class = "mail-reading-well") {
                                        box(class = "mail-paper-sheet") {
                                            OriginalBody(
                                                raw = Arc::clone(&raw),
                                                scroll_host = scroll_host,
                                                width_host = width_probe,
                                                options = Options::default(),
                                                view = {ViewState {
                                                    zoom,
                                                    theme,
                                                    visible: Signal::stored_local(true),
                                                    current: Signal::stored_local(true),
                                                }},
                                                actions = actions,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                })
                .context("build stability test app")?;

            let original_label = text("mail-original");
            handler
                .drive(move |app| -> std::result::Result<(), PlatformError> {
                    let mut harness = zgui_platform_headless::Harness::new(app);
                    harness.redraw_on_configure(true);
                    if let Some(offscreen) = harness.platform().offscreens().first() {
                        offscreen.set_a11y_listener(true);
                    }
                    harness.deliver_to_first(SurfaceEvent::Focused(true));
                    if (scale - 1.0).abs() > 0.01 {
                        harness.deliver_to_first(SurfaceEvent::ScaleFactorChanged {
                            scale_factor: scale,
                            size: zgui::geom::Size::new(
                                zgui::geom::DevicePx((720.0 * scale) as f32),
                                zgui::geom::DevicePx((600.0 * scale) as f32),
                            ),
                        });
                    }
                    pump_frames(&mut harness);
                    let capture = reg_clone.primary();
                    let mut semantic = SemanticStore::default();

                    let outcome = (|| -> Result<()> {
                        for &width in widths {
                            harness.deliver_to_first(SurfaceEvent::Resized(zgui::geom::Size::new(
                                zgui::geom::DevicePx((width * scale as f32).round()),
                                zgui::geom::DevicePx((600.0 * scale as f32).round()),
                            )));
                            harness.pump();
                            // Let the resize render settle, then verify zero residual frame churn.
                            for _ in 0..8 {
                                step_frame(&mut harness, 16);
                                std::thread::sleep(Duration::from_millis(8));
                            }
                            let settled_frames = capture.borrow().frames();
                            for _ in 0..16 {
                                step_frame(&mut harness, 16);
                                std::thread::sleep(Duration::from_millis(6));
                            }
                            let churn = capture.borrow().frames() - settled_frames;
                            ensure!(
                                churn == 0,
                                "[{name}] W={width} scale={scale} kept oscillating after settle ({churn} extra frames)"
                            );
                            semantic.ingest_from(&harness);
                            let doc = semantic
                                .find_exact(Some(Role::Document), &original_label)
                                .and_then(|n| n.bounds)
                                .with_context(|| format!("[{name}] W={width} missing document bounds"))?;
                            ensure!(
                                doc.width() > 200.0 && doc.height() > 200.0,
                                "[{name}] W={width} document collapsed: {doc:?}"
                            );
                            if capture.borrow().gpu_backed() {
                                let img = capture
                                    .borrow()
                                    .latest_rgba()
                                    .context("missing rendered frame")?;
                                let bright = bright_fraction(
                                    &img,
                                    (30.0 * scale as f32) as u32,
                                    (160.0 * scale as f32) as u32,
                                    ((width - 45.0) * scale as f32) as u32,
                                    (560.0 * scale as f32) as u32,
                                );
                                ensure!(
                                    bright > 0.80,
                                    "[{name}] W={width} scale={scale} failed to paint bright email surface (bright={bright:.3})"
                                );
                            }
                        }
                        Ok(())
                    })();
                    if let Err(err) = outcome {
                        *scenario_err_out.borrow_mut() = Some(err);
                    }
                    harness.shut_down();
                    Ok(())
                })
                .map_err(|e| anyhow::anyhow!("stability drive failed: {e}"))?;
            common.supervisor.scope().cancel();
            if let Some(err) = scenario_err.borrow_mut().take() {
                return Err(err);
            }
        }
        Ok(())
    }

    #[test]
    fn viewport_horizontal_scroll_with_shift_wheel_and_sticky_header() -> Result<()> {
        use crate::features::render::{CanvasTheme, Options};
        use crate::widgets::original_body::{Actions, OriginalBodyProps, ViewState};
        use zgui::app::app;
        use zgui::geom::{CssPx, Point};
        use zgui::platform::PlatformError;
        use zgui::prelude::*;
        use zgui::reactive::UnsyncCallback;
        use zgui::vocab::{
            Modifiers, PointerId, PointerKind, ScrollDelta, ScrollPhase, Timestamp, WheelEvent,
        };

        let raw: Arc<[u8]> = Arc::from(
            concat!(
                "Content-Type: text/html; charset=utf-8\r\n\r\n",
                "<!doctype html><html><body style='margin:0;padding:0'>",
                "<table width='800' cellspacing='0' cellpadding='0' style='width:800px;border-collapse:collapse;background:#ffffff;color:#222222'>",
                "<tr>",
                "<td style='box-sizing:border-box;width:220px;height:1600px;vertical-align:top;padding:20px;background:#e8f0fe'>",
                "<h2 style='margin:0;color:#1a73e8'>Left Column</h2><p>Styled legacy email</p>",
                "</td>",
                "<td style='box-sizing:border-box;width:420px;height:1600px;vertical-align:top;padding:20px;background:#ffffff'>",
                "<p>Center reading content at 1:1 CSS pixels.</p>",
                "</td>",
                "<td style='box-sizing:border-box;width:160px;height:1600px;vertical-align:top;padding:20px;background:#00c853;color:#ffffff'>",
                "<b>Right Edge</b>",
                "</td>",
                "</tr></table></body></html>"
            )
            .as_bytes(),
        );

        let common = Rc::new(ProcessResources::new(false, None)?);
        let registry = super::super::capture::CaptureRegistry::default();
        let reg_clone = registry.clone();
        let common_ctx = Rc::clone(&common);
        let scenario_err: Rc<std::cell::RefCell<Option<anyhow::Error>>> =
            Rc::new(std::cell::RefCell::new(None));
        let scenario_err_out = Rc::clone(&scenario_err);
        let scroll_metrics: Rc<std::cell::RefCell<(f32, f32, f32, f32)>> =
            Rc::new(std::cell::RefCell::new((0.0, 0.0, 0.0, 0.0)));
        let scroll_metrics_out = Rc::clone(&scroll_metrics);

        let handler = app()
            .with_size(500.0, 560.0)
            .with_renderer(super::super::capture::renderer_factory(registry))
            .with_context(move || {
                let gds = common_ctx.install_gds();
                gds.appearance().motion().set_enabled(false);
                let _ = gds.appearance().theme().apply(
                    &gds::appearance::theme::Appearance {
                        mode: gds::appearance::theme::ModePreference::Dark,
                        ..Default::default()
                    },
                );
            })
            .into_handler(move || {
                let _ = gds::app::Gds::current().appearance().install_window_sheet();
                crate::pages::mailbox::styles::install();
                let scroll_host = NodeRef::new();
                let width_probe = NodeRef::new();
                let doc_scroll = scroll_host.observe_scroll();
                let metrics_sink = Rc::clone(&scroll_metrics);
                let track_scroll = zgui::reactive::RenderEffect::new(move |_| {
                    let s = doc_scroll.get();
                    *metrics_sink.borrow_mut() = (
                        s.offset.x.0,
                        s.offset.y.0,
                        s.scrollport.width.0,
                        s.content_size.width.0,
                    );
                });
                zgui::reactive::on_cleanup_local(move || drop(track_scroll));
                let viewport_width = move || {
                    let w = doc_scroll.get().scrollport.width.0;
                    (w >= 1.0).then(|| {
                        let css = crate::widgets::original_body::css_px_floor(
                            w,
                            scroll_host.scale().max(1.0),
                        );
                        format!("{css:.2}px")
                    })
                };
                let zoom = RwSignal::new(100_u16);
                let theme = Signal::stored_local(CanvasTheme {
                    dark: true,
                    background: [0x1c, 0x22, 0x1e],
                    foreground: [0xe6, 0xeb, 0xe8],
                    link: [0x8a, 0xb4, 0xf8],
                });
                let actions = Actions {
                    open_link: UnsyncCallback::new(|_| {}),
                    copy: UnsyncCallback::new(|_| {}),
                    adjust_zoom: UnsyncCallback::new(|_| {}),
                    failed: UnsyncCallback::new(|e| panic!("unexpected render failure: {e}")),
                };
                view! {
                    column(class = "mail-document-pane", style:height = "100%") {
                        column(
                            class = "mail-document-scroll",
                            node_ref = scroll_host,
                            on:wheel = move |ev: &mut EventCx<'_, events::Wheel>| {
                                crate::widgets::original_body::handle_shift_wheel(scroll_host, ev);
                            },
                        ) {
                            column(
                                class = "mail-document",
                                class:mail-document-scrollable = move || doc_scroll.get().scrollport.width.0 >= 1.0,
                            ) {
                                column(class = "mail-document-pinned", style:width = viewport_width) {
                                    box(
                                        a11y:role = Role::Heading,
                                        a11y:label = "Pinned Subject Header",
                                        style:height = "96px",
                                        style:padding = "16px 24px",
                                        style:flex = "none",
                                    ) {
                                        text(class = "mail-subject") {"Pinned Subject Header"}
                                    }
                                }
                                box(class = "mail-reading-well mail-reading-ruler", style:width = viewport_width) {
                                    box(class = "mail-paper-sheet mail-reading-ruler-sheet") {
                                        box(class = "mail-reading-ruler-inner", node_ref = width_probe) {}
                                    }
                                }
                                box(class = "mail-reading-well") {
                                    box(class = "mail-paper-sheet") {
                                        OriginalBody(
                                            raw = Arc::clone(&raw),
                                            scroll_host = scroll_host,
                                            width_host = width_probe,
                                            options = Options::default(),
                                            view = {ViewState {
                                                zoom,
                                                theme,
                                                visible: Signal::stored_local(true),
                                                current: Signal::stored_local(true),
                                            }},
                                            actions = actions,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            })
            .context("build horizontal scroll test app")?;

        let dump_dir = std::env::var_os("GDS_MAIL_HSCROLL_DUMP").map(std::path::PathBuf::from);
        handler
            .drive(move |app| -> std::result::Result<(), PlatformError> {
                let mut harness = zgui_platform_headless::Harness::new(app);
                harness.redraw_on_configure(true);
                if let Some(offscreen) = harness.platform().offscreens().first() {
                    offscreen.set_a11y_listener(true);
                }
                harness.deliver_to_first(SurfaceEvent::Focused(true));
                pump_frames(&mut harness);
                for _ in 0..10 {
                    step_frame(&mut harness, 16);
                    std::thread::sleep(Duration::from_millis(8));
                }
                let capture = reg_clone.primary();
                let mut semantic = SemanticStore::default();

                let outcome = (|| -> Result<()> {
                    let (ox0, oy0, port_w, content_w) = *scroll_metrics_out.borrow();
                    ensure!(
                        ox0.abs() < 1.0 && oy0.abs() < 1.0,
                        "expected initial scroll offset (0, 0), got ({ox0}, {oy0})"
                    );
                    ensure!(
                        content_w > port_w + 300.0,
                        "expected viewport-level horizontal overflow (content={content_w}, port={port_w})"
                    );

                    semantic.ingest_from(&harness);
                    let header_before = semantic
                        .find_exact(Some(Role::Heading), "Pinned Subject Header")
                        .and_then(|n| n.bounds)
                        .context("missing sticky header before scroll")?;
                    ensure!(
                        header_before.x0.abs() <= 2.0,
                        "header should start at x=0, got {header_before:?}"
                    );

                    let count_green = |img: &image::RgbaImage| {
                        img.pixels()
                            .filter(|p| p.0[1] > 180 && p.0[0] < 40 && p.0[2] < 120)
                            .count()
                    };
                    let count_blue_tint = |img: &image::RgbaImage| {
                        img.pixels()
                            .filter(|p| {
                                p.0[0] > 215
                                    && p.0[1] > 225
                                    && p.0[2] > 245
                                    && p.0[2] > p.0[0].saturating_add(10)
                            })
                            .count()
                    };

                    if capture.borrow().gpu_backed() {
                        let before_img = capture
                            .borrow()
                            .latest_rgba()
                            .context("missing initial frame")?;
                        if let Some(dir) = &dump_dir {
                            let _ = std::fs::create_dir_all(dir);
                            let _ = before_img.save(dir.join("wide_before_shift_wheel.png"));
                        }
                        ensure!(
                            count_blue_tint(&before_img) > 5000,
                            "expected left column visible before scroll"
                        );
                        ensure!(
                            count_green(&before_img) == 0,
                            "right-edge green column should be off-screen before horizontal scroll"
                        );
                    }

                    // Deliver Shift + Wheel downward over the reading viewport at y=0.
                    harness.deliver_to_first(SurfaceEvent::Wheel {
                        event: WheelEvent {
                            delta: ScrollDelta::Lines { x: 0.0, y: 10.0 },
                            phase: ScrollPhase::Discrete,
                            position: Point::new(CssPx(250.0), CssPx(300.0)),
                            id: PointerId::MOUSE,
                            kind: PointerKind::Mouse,
                        },
                        modifiers: Modifiers::SHIFT,
                        timestamp: Timestamp::from_origin(Duration::from_millis(200)),
                    });
                    for _ in 0..10 {
                        step_frame(&mut harness, 16);
                        std::thread::sleep(Duration::from_millis(8));
                    }

                    let (ox1, oy1, _, _) = *scroll_metrics_out.borrow();
                    ensure!(
                        ox1 > 300.0,
                        "Shift+Wheel should pan horizontally to right edge, got offset.x={ox1}"
                    );
                    ensure!(
                        oy1.abs() < 1.0,
                        "Shift+Wheel must not scroll vertically, got offset.y={oy1}"
                    );

                    semantic.ingest_from(&harness);
                    let header_after = semantic
                        .find_exact(Some(Role::Heading), "Pinned Subject Header")
                        .and_then(|n| n.bounds)
                        .context("missing sticky header after scroll")?;
                    ensure!(
                        (header_after.x0 - header_before.x0).abs() <= 2.0,
                        "sticky header drifted horizontally on pan: before={header_before:?}, after={header_after:?}"
                    );

                    if capture.borrow().gpu_backed() {
                        let after_img = capture
                            .borrow()
                            .latest_rgba()
                            .context("missing scrolled frame")?;
                        if let Some(dir) = &dump_dir {
                            let _ = after_img.save(dir.join("wide_after_shift_wheel.png"));
                        }
                        ensure!(
                            count_green(&after_img) > 5000,
                            "expected right-edge green column painted after Shift+Wheel pan"
                        );
                        // Verify the bottom horizontal scrollbar gutter (y=545..560) is NEVER
                        // painted over by the white email sheet!
                        let gutter_white = (40..360)
                            .filter(|&x| {
                                let p = after_img.get_pixel(x, 552).0;
                                p[0] > 230 && p[1] > 230 && p[2] > 230
                            })
                            .count();
                        ensure!(
                            gutter_white == 0,
                            "email surface painted over horizontal scrollbar gutter ({gutter_white} white pixels at y=552)"
                        );
                    }
                    Ok(())
                })();
                if let Err(err) = outcome {
                    *scenario_err_out.borrow_mut() = Some(err);
                }
                Ok(())
            })
            .context("drive horizontal scroll test app")?;

        if let Some(err) = scenario_err.borrow_mut().take() {
            return Err(err);
        }
        Ok(())
    }
}
