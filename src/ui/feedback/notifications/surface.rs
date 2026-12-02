use zgui::prelude::*;
use zgui::reactive::{Memo, Signal};
use zgui::runtime::try_use_clipboard;
use zgui::view::AttrName;
use zgui::{css, view};

use super::{
    Level, MAX_CONTENT_HEIGHT, NotificationQueue, PresentedNotification, Report, more_items_label,
    visible_details,
};
use crate::app::Gds;
use crate::ui::actions::Command;
use crate::ui::button::IconButtonProps;
use crate::ui::icon::{IconName, IconProps};

pub(super) const SHEET: &str = css!(
    r#"
    .gds-notification-card {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 10px 12px;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background: var(--gds-panel);
        color: var(--gds-panel-foreground);
        box-shadow: var(--gds-elevation-toast);
        outline: 1px solid transparent;
        outline-offset: -1px;
        font-family: var(--gds-font-sans);
        opacity: 1;
        transform: translateX(0px) translateY(0px) scale(1);
        animation: gds-notification-in var(--gds-motion-normal, 160ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1)) both;
    }

    .gds-notification-card[data-state="closed"] {
        pointer-events: none;
        animation: gds-notification-out var(--gds-motion-inline, 140ms) var(--gds-motion-ease-in, cubic-bezier(0.4, 0, 1, 1)) forwards;
    }

    .gds-notification-card[data-reduced-motion="true"] {
        animation: none;
        transform: none;
    }

    @keyframes gds-notification-in {
        from {
            opacity: 0;
            transform: translateX(0px) translateY(-8px) scale(0.985);
        }
        to {
            opacity: 1;
            transform: translateX(0px) translateY(0px) scale(1);
        }
    }

    @keyframes gds-notification-out {
        from {
            opacity: 1;
            transform: translateX(0px) translateY(0px) scale(1);
        }
        to {
            opacity: 0;
            transform: translateX(14px) translateY(0px) scale(0.985);
        }
    }

    .gds-notification-card[data-focus-visible="true"] {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }

    .gds-notification-header {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        min-width: 0;
    }

    .gds-notification-icon {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        height: 20px;
        flex-shrink: 0;
        color: var(--gds-panel-foreground);
    }

    .gds-notification-card[data-level="info"] .gds-notification-icon {
        color: var(--gds-primary);
    }

    .gds-notification-card[data-level="success"] .gds-notification-icon {
        color: var(--gds-success);
    }

    .gds-notification-card[data-level="warning"] .gds-notification-icon {
        color: var(--gds-warning);
    }

    .gds-notification-card[data-level="error"] .gds-notification-icon {
        color: var(--gds-error);
    }

    .gds-notification-content {
        display: flex;
        flex-direction: column;
        justify-content: center;
        flex: 1 1 auto;
        min-width: 0;
        min-height: 20px;
        gap: 4px;
        overflow-y: auto;
    }

    .gds-notification-summary {
        width: 100%;
        min-width: 0;
        font-size: var(--gds-text-sm, 14px);
        font-weight: 400;
        line-height: 1.4;
        color: var(--gds-panel-foreground);
        overflow-wrap: anywhere;
    }

    .gds-notification-card[data-has-details="true"] .gds-notification-summary {
        font-weight: 600;
    }

    .gds-notification-actions {
        display: flex;
        align-items: center;
        gap: 2px;
        flex-shrink: 0;
        margin-top: -6px;
        margin-bottom: -6px;
        margin-right: -4px;
    }

    .gds-notification-detail-line {
        width: 100%;
        min-width: 0;
        font-size: var(--gds-text-xs, 12px);
        line-height: 1.35;
        color: var(--gds-muted-foreground);
        overflow-wrap: anywhere;
    }
    "#
);

fn level_icon(level: Level) -> IconName {
    match level {
        Level::Info => IconName::Info,
        Level::Success => IconName::CircleCheck,
        Level::Warning => IconName::TriangleAlert,
        Level::Error => IconName::CircleAlert,
    }
}

fn detail_lines(report: &Report) -> Vec<String> {
    let (shown_slice, remaining) = visible_details(&report.details);
    let mut visible_rows: Vec<String> = shown_slice.to_vec();
    if remaining > 0 {
        visible_rows.push(more_items_label(remaining));
    }
    visible_rows
}

/// Renders one opaque `--gds-panel` notification card with AT-SPI `'notification'` (`Role::Alert`
/// outer card + `Role::Alert`/`Role::Status` inner content), `1px` inset keyboard contour,
/// `160ms` enter / `140ms` exit motion (disabled under reduced motion), static `"And N more
/// items"` overflow (`DETAIL_LIMIT = 4`), and untruncated clipboard copy.
pub(super) fn render_notification(
    queue: NotificationQueue,
    entry: PresentedNotification,
) -> AnyView {
    let id = entry.id;
    let initial_for_copy = entry.report;
    let initial_for_report = initial_for_copy.clone();
    let current_report = Signal::derive_local(move || {
        queue
            .presented_report(id)
            .unwrap_or_else(|| initial_for_report.clone())
    });
    let details = Memo::new(move |_| current_report.with(detail_lines));
    let detail_count = Memo::new(move |_| details.with(Vec::len));
    let leaving = Signal::derive_local(move || queue.is_leaving(id));
    let icon = Signal::derive_local(move || level_icon(current_report.with(|r| r.level)));

    let copy_label = crate::ui::support::i18n_signal_or("notification-copy", "Copy notification");
    let close_label =
        crate::ui::support::i18n_signal_or("notification-close", "Close current notification");

    let card_ref = NodeRef::new();
    queue.register_card_ref(id, card_ref);

    let max_content_px = format!("{MAX_CONTENT_HEIGHT}px");
    let is_current_target =
        Signal::derive_local(move || !leaving.get() && queue.target_id() == Some(id));

    let card_a11y = A11yBinding::new(Role::Alert)
        .label(move || current_report.with(|r| r.summary.clone()))
        .live(move || current_report.with(|r| r.level.a11y_live()))
        .hidden(move || leaving.get());
    let content_a11y =
        A11yBinding::with_role(move || current_report.with(|r| r.level.content_role()))
            .label(move || current_report.with(|r| r.summary.clone()));

    let card_attrs = Attrs::new()
        .attribute(AttrName::new("data-state"), move || {
            Some(if leaving.get() { "closed" } else { "open" }.to_owned())
        })
        .attribute(AttrName::new("data-reduced-motion"), move || {
            Gds::try_current()
                .is_some_and(|gds| gds.appearance().motion().reduced())
                .then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-level"), move || {
            Some(current_report.with(|r| r.level.as_str().to_owned()))
        })
        .attribute(AttrName::new("data-has-details"), move || {
            current_report
                .with(|r| !r.details.is_empty())
                .then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-selected"), move || {
            (!leaving.get() && queue.focused().get() && queue.selected_id().get() == Some(id))
                .then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-focus-visible"), move || {
            (!leaving.get()
                && queue.focused().get()
                && queue.focus_visible().get()
                && queue.selected_id().get() == Some(id))
            .then(|| "true".to_owned())
        })
        .a11y_from(card_a11y);

    AnyView::new(view! {
        column(
            node_ref = card_ref,
            class = "gds-notification-card",
            tabindex = Focus::Programmatic,
            {..card_attrs},
            on:pointer_enter = move |_| {
                if !queue.is_leaving_untracked(id) {
                    queue.set_hovered(id, true);
                }
            },
            on:pointer_leave = move |_| {
                if !queue.is_leaving_untracked(id) {
                    queue.set_hovered(id, false);
                }
            },
            on:pointer_down = move |_| {
                if !queue.is_leaving_untracked(id) {
                    queue.mark_pointer_press(id);
                }
            },
            on:focus_in = move |ev: &mut EventCx<'_, zgui::view::events::FocusIn>| {
                if !queue.is_leaving_untracked(id) {
                    queue.mark_card_focused(id, ev.cause);
                }
            },
            on:animation_end = move |ev: &mut EventCx<'_, zgui::view::events::AnimationEnd>| {
                if ev.name.as_str() == "gds-notification-out" {
                    queue.finish_exit(id);
                }
            },
        ) {
            row(class = "gds-notification-header") {
                box(class = "gds-notification-icon", a11y:hidden = true) {
                    Icon(name = icon)
                }
                column(
                    class = "gds-notification-content",
                    style:max-height = max_content_px,
                    {..Attrs::new().a11y_from(content_a11y)},
                ) {
                    text(class = "gds-notification-summary") {{move || {
                        current_report.with(|r| r.summary.clone())
                    }}}
                    for index in move || 0..detail_count.get(), key = |index: &usize| *index {
                        text(class = "gds-notification-detail-line") {{move || {
                            details.with(|lines| lines.get(index).cloned().unwrap_or_default())
                        }}}
                    }
                }
                row(class = "gds-notification-actions") {
                    IconButton(
                        icon = IconName::Copy,
                        label = copy_label,
                        attr:tabindex = "-1",
                        on:click = move |ev: &mut EventCx<'_, zgui::view::events::Click>| {
                            ev.stop_propagation();
                            if let Some(clipboard) = try_use_clipboard() {
                                let text = queue
                                    .presented_report_untracked(id)
                                    .unwrap_or_else(|| initial_for_copy.clone())
                                    .copy_text();
                                clipboard.set_text(ClipboardKind::Standard, text);
                            }
                        }
                    )
                    IconButton(
                        icon = IconName::X,
                        label = close_label,
                        attr:tabindex = "-1",
                        command = Command::CloseNotification,
                        shortcut_enabled = is_current_target,
                        on:click = move |ev: &mut EventCx<'_, zgui::view::events::Click>| {
                            ev.stop_propagation();
                            queue.dismiss(id);
                        }
                    )
                }
            }
        }
    })
}
