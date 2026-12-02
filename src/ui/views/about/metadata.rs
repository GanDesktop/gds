use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal};
use zgui::view::{TimeoutHandle, Timers, events};
use zgui::vocab::{Key, Modifiers, NamedKey};

use crate::app::Gds;
use crate::ui::support::i18n_text_or;

pub const WIDTH: f32 = 420.;
pub const HEIGHT: f32 = 408.;

const COPIED_RESET_DURATION: Duration = Duration::from_millis(1800);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DetailsPage {
    Credits,
    License,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Overview,
    Details(DetailsPage),
}

pub(super) fn localized(key: &'static str, fallback: &'static str) -> String {
    i18n_text_or(key, fallback)
}

pub(super) fn is_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("https://") || trimmed.starts_with("http://")
}

pub(super) fn display_url(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    without_scheme.trim_end_matches('/').to_owned()
}

pub(super) fn is_activate_key(ev: &EventCx<'_, events::KeyDown>) -> bool {
    !ev.repeat
        && ev.modifiers.held().is_empty()
        && (ev.key == Key::Named(NamedKey::Enter) || ev.key == Key::Character(" ".into()))
}

pub(super) fn is_back_key(key: &Key, modifiers: Modifiers) -> bool {
    let held = modifiers.held();
    (held.is_empty() && *key == Key::Named(NamedKey::Escape))
        || (held == Modifiers::ALT && *key == Key::Named(NamedKey::ArrowLeft))
}

pub(super) fn open_external_url(url: &str) {
    let trimmed = url.trim();
    if !is_http_url(trimmed) {
        return;
    }
    if let Some(gds) = Gds::try_current() {
        gds.ui().open_url(trimmed);
    } else {
        tracing::warn!(
            url = trimmed,
            "cannot launch external URL from About view without installed GDS services"
        );
        crate::ui::notifications::report(
            crate::ui::notifications::Report::new(
                crate::ui::notifications::Level::Error,
                format!("Cannot open {trimmed}"),
            )
            .detail("application services are unavailable"),
        );
    }
}

pub(super) fn copy_text(
    text: &'static str,
    copied: RwSignal<bool, LocalStorage>,
    reset_timer: &Rc<RefCell<Option<TimeoutHandle>>>,
) {
    if let Some(clipboard) = try_use_clipboard() {
        clipboard.set_text(ClipboardKind::Standard, text);
    }
    copied.set(true);

    let prev = reset_timer.borrow_mut().take();
    drop(prev);

    if let Some(timers) = Timers::current() {
        let handle = timers.set_timeout(COPIED_RESET_DURATION, move || {
            let _ = copied.try_set(false);
        });
        *reset_timer.borrow_mut() = Some(handle);
    }
}
