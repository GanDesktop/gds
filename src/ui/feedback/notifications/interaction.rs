use zgui::prelude::*;
use zgui::runtime::try_use_clipboard;

use super::NotificationQueue;

/// Toggles keyboard focus into or out of the notification stack (`Alt+N`, `shortcuts.md` §1):
/// focuses the newest/selected notification when unfocused, and restores the prior focus target
/// when pressed again while focused.
pub fn focus() {
    if let Some(queue) = NotificationQueue::current() {
        focus_in(queue);
    }
}

pub(crate) fn focus_in(queue: NotificationQueue) {
    if queue.focused().get_untracked() {
        queue.clear_focus(true);
        return;
    }
    let selected = queue.selected_id().get_untracked();
    let target_id = queue.items().with_untracked(|items| {
        if items.is_empty() {
            return None;
        }
        Some(
            selected
                .filter(|id| items.iter().any(|item| item.id == *id))
                .unwrap_or(items[0].id),
        )
    });
    let Some(target_id) = target_id else {
        return;
    };
    queue.capture_previous_focus();
    queue.focus_notification(target_id);
}

/// Dismisses the currently focused notification, or the newest notification when unfocused (`Alt+X`).
pub fn close_current() {
    if let Some(queue) = NotificationQueue::current() {
        close_current_in(queue);
    }
}

pub(crate) fn close_current_in(queue: NotificationQueue) {
    let focused = queue.focused().get_untracked();
    let selected = focused
        .then(|| queue.selected_id().get_untracked())
        .flatten();
    let target = queue.items().with_untracked(|items| {
        selected
            .filter(|id| items.iter().any(|item| item.id == *id))
            .or_else(|| items.first().map(|item| item.id))
    });
    if let Some(id) = target {
        queue.dismiss(id);
    }
}

/// Dismisses every active notification and restores any captured prior window focus (`Alt+Shift+X`).
pub fn close_all() {
    if let Some(queue) = NotificationQueue::current() {
        close_all_in(queue);
    }
}

pub(crate) fn close_all_in(queue: NotificationQueue) {
    queue.dismiss_all();
}

/// Returns `true` when keyboard focus currently sits inside the notification stack.
#[must_use]
pub fn is_focused() -> bool {
    NotificationQueue::current().is_some_and(|queue| queue.focused().get_untracked())
}

#[cfg(test)]
pub(crate) fn select_next() {
    if let Some(queue) = NotificationQueue::current() {
        select_next_in(queue);
    }
}

pub(crate) fn select_next_in(queue: NotificationQueue) {
    move_selection(queue, 1);
}

pub(crate) fn select_prev_in(queue: NotificationQueue) {
    move_selection(queue, -1);
}

pub(crate) fn select_first_in(queue: NotificationQueue) {
    if let Some(id) = queue
        .items()
        .with_untracked(|items| items.first().map(|item| item.id))
    {
        queue.focus_notification(id);
    }
}

pub(crate) fn select_last_in(queue: NotificationQueue) {
    if let Some(id) = queue
        .items()
        .with_untracked(|items| items.last().map(|item| item.id))
    {
        queue.focus_notification(id);
    }
}

pub(crate) fn copy_selected_in(queue: NotificationQueue) {
    let selected = queue.selected_id().get_untracked();
    let copied = queue.items().with_untracked(|items| {
        selected
            .and_then(|id| items.iter().find(|item| item.id == id))
            .or_else(|| items.first())
            .map(|entry| entry.report.copy_text())
    });
    if let Some(text) = copied
        && let Some(clipboard) = try_use_clipboard()
    {
        clipboard.set_text(ClipboardKind::Standard, text);
    }
}

fn move_selection(queue: NotificationQueue, delta: isize) {
    let selected = queue.selected_id().get_untracked();
    let next_id = queue.items().with_untracked(|items| {
        if items.is_empty() {
            return None;
        }
        let current_index = selected
            .and_then(|id| items.iter().position(|item| item.id == id))
            .unwrap_or(0);
        let len = items.len();
        let next_index = if delta >= 0 {
            (current_index + 1).min(len - 1)
        } else {
            current_index.saturating_sub(1)
        };
        Some(items[next_index].id)
    });
    if let Some(id) = next_id {
        queue.focus_notification(id);
    }
}
