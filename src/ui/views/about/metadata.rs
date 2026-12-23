use zgui::vocab::{Key, KeyEvent, Modifiers, NamedKey};

use crate::app::Gds;
use crate::ui::shortcut::Shortcut;
use crate::ui::support::i18n_text_or;

pub const WIDTH: f32 = 420.;
pub const HEIGHT: f32 = 408.;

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

pub(super) fn is_activate_key(event: &KeyEvent, modifiers: Modifiers) -> bool {
    Shortcut::new(Key::Named(NamedKey::Enter), Modifiers::NONE).matches_event(event, modifiers)
        || Shortcut::new(Key::Named(NamedKey::Space), Modifiers::NONE)
            .matches_event(event, modifiers)
}

pub(super) fn is_back_key(key: &Key, modifiers: Modifiers) -> bool {
    Shortcut::new(Key::Named(NamedKey::Escape), Modifiers::NONE).matches(key, modifiers)
        || Shortcut::new(Key::Named(NamedKey::ArrowLeft), Modifiers::ALT).matches(key, modifiers)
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
