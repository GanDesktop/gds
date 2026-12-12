use zgui::prelude::*;
use zgui::reactive::Signal;
use zgui::runtime::try_use_clipboard;
use zgui::view::AttrName;
use zgui::{include_css, view};

use super::{
    Level, MAX_CONTENT_HEIGHT, Notification, NotificationQueue, Report, more_items_label,
    visible_details,
};
use crate::app::Gds;
use crate::ui::Shortcut;
use crate::ui::actions::Command;
use crate::ui::button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps};
use crate::ui::icon::{IconName, IconProps};

pub(super) const SHEET: &str = include_css!("surface.css");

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
pub(super) fn render_notification(queue: NotificationQueue, entry: Notification) -> AnyView {
    let id = entry.id;
    let report = entry.report;
    let copy_text = report.copy_text();
    let summary = report.summary.clone();
    let summary_for_card = summary.clone();
    let summary_for_content = summary.clone();
    let level = report.level;
    let has_details = !report.details.is_empty();
    let details = detail_lines(&report);
    let action = report.action;
    let leaving = Signal::derive_local(move || queue.is_leaving(id));

    let copy_label = crate::ui::support::i18n_signal_or("notification-copy", "Copy notification");
    let close_label =
        crate::ui::support::i18n_signal_or("notification-close", "Close current notification");

    let card_ref = NodeRef::new();
    queue.register_card_ref(id, card_ref);

    let max_content_px = format!("{MAX_CONTENT_HEIGHT}px");
    let is_current_target =
        Signal::derive_local(move || !leaving.get() && queue.target_id() == Some(id));

    let card_a11y = A11yBinding::new(Role::Alert)
        .label(summary_for_card)
        .live(level.a11y_live())
        .hidden(move || leaving.get());
    let content_a11y = A11yBinding::new(level.content_role()).label(summary_for_content);

    let card_attrs = Attrs::new()
        .attribute(AttrName::new("data-state"), move || {
            Some(if leaving.get() { "closed" } else { "open" }.to_owned())
        })
        .attribute(AttrName::new("data-reduced-motion"), move || {
            Gds::try_current()
                .is_some_and(|gds| gds.appearance().motion().reduced())
                .then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-level"), level.as_str())
        .attribute(
            AttrName::new("data-has-details"),
            has_details.then(|| "true".to_owned()),
        )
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

    let detail_views: Vec<AnyView> = details
        .into_iter()
        .map(|line| AnyView::new(view! { text(class = "gds-notification-detail-line") {{line}} }))
        .collect();

    let action_row = action.map(|action| {
        let label = action.label.clone();
        view! {
            row(class = "gds-notification-action-row") {
                Button(
                    size = ButtonSize::Sm,
                    variant = ButtonVariant::Outline,
                    on:click = move |ev: &mut EventCx<'_, zgui::view::events::Click>| {
                        ev.stop_propagation();
                        action.invoke();
                        queue.dismiss(id);
                    }
                ) {{label}}
            }
        }
    });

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
                    Icon(name = level_icon(level))
                }
                column(
                    class = "gds-notification-content",
                    style:max-height = max_content_px,
                    {..Attrs::new().a11y_from(content_a11y)},
                ) {
                    text(class = "gds-notification-summary") {{summary}}
                    {detail_views}
                }
                row(class = "gds-notification-actions") {
                    IconButton(
                        icon = IconName::Copy,
                        label = copy_label,
                        attr:tabindex = "-1",
                        on:click = move |ev: &mut EventCx<'_, zgui::view::events::Click>| {
                            ev.stop_propagation();
                            if let Some(clipboard) = try_use_clipboard() {
                                clipboard.set_text(ClipboardKind::Standard, copy_text.clone());
                            }
                        }
                    )
                    IconButton(
                        icon = IconName::X,
                        label = close_label,
                        attr:tabindex = "-1",
                        shortcut = Shortcut::command(Command::CloseNotification),
                        shortcut_enabled = is_current_target,
                        on:click = move |ev: &mut EventCx<'_, zgui::view::events::Click>| {
                            ev.stop_propagation();
                            queue.dismiss(id);
                        }
                    )
                }
            }
            {action_row}
        }
    })
}
