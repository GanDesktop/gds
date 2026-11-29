//! Validate presentation changes before committing the application snapshot.
//!
//! Pure in-memory validation (opacity bounds, font-size bounds, custom theme relative-path syntax,
//! embedded language catalogs) runs synchronously on the UI thread, while blocking theme I/O
//! (system shell IPC/files, custom theme files) and Fontconfig font resolution run asynchronously
//! on a supervised worker thread.

use super::Preferences;
use crate::shared::i18n;
use gds::{
    app::Gds,
    appearance::{icon_theme, theme, typography},
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Theme(#[from] theme::Error),
    #[error(transparent)]
    Language(#[from] i18n::Error),
    #[error(transparent)]
    Typography(#[from] typography::Error),
}

pub(super) struct AsyncJob {
    appearance: Option<(theme::Appearance, theme::Mode)>,
    font: Option<typography::Preferences>,
}

impl AsyncJob {
    pub(super) fn has_appearance(&self) -> bool {
        self.appearance.is_some()
    }

    pub(super) fn has_font(&self) -> bool {
        self.font.is_some()
    }

    pub(super) fn run(self, cancel: &CancellationToken) -> Result<AsyncPrepared, Error> {
        if cancel.is_cancelled() {
            return Err(theme::Error::Cancelled.into());
        }
        let theme = self
            .appearance
            .map(|(appearance, platform_mode)| {
                appearance.prepare_cancellable(platform_mode, cancel)
            })
            .transpose()?;
        let (font_resolved, font_prefs) = match self.font {
            Some(font) => {
                if cancel.is_cancelled() {
                    return Err(theme::Error::Cancelled.into());
                }
                let resolved = font.resolve()?;
                (Some(resolved), Some(font))
            }
            None => (None, None),
        };
        Ok(AsyncPrepared {
            theme,
            font_resolved,
            font_prefs,
        })
    }
}

pub(super) struct AsyncPrepared {
    theme: Option<theme::Prepared>,
    font_resolved: Option<typography::Resolved>,
    font_prefs: Option<typography::Preferences>,
}

impl AsyncPrepared {
    pub(super) fn appearance(&self) -> Option<&theme::Appearance> {
        self.theme.as_ref().map(theme::Prepared::appearance)
    }

    pub(super) fn font(&self) -> Option<&typography::Preferences> {
        self.font_prefs.as_ref()
    }

    pub(super) fn install(self) {
        let gds = Gds::current();
        if let Some(theme) = self.theme {
            gds.appearance().theme().adopt_hot_reload(&theme);
            gds.appearance()
                .theme()
                .install(theme)
                .expect("prepared theme has valid opacity");
        }
        if let Some(resolved) = self.font_resolved {
            gds.appearance().typography().install_resolved(resolved);
        }
    }
}

pub(super) struct SyncPrepared {
    opacity: Option<(f32, f32)>,
    rounded_corners: Option<bool>,
    icon_theme: Option<icon_theme::Source>,
    language: Option<gds::i18n::Catalog>,
    time_format: Option<gds::ui::time::Format>,
    animations_enabled: Option<bool>,
    async_job: Option<AsyncJob>,
}

impl SyncPrepared {
    pub(super) fn new(preferences: &Preferences, previous: &Preferences) -> Result<Self, Error> {
        let appearance_changed = preferences.appearance != previous.appearance;
        if appearance_changed {
            preferences.appearance.validate_fast()?;
        }
        let font_changed = preferences.font != previous.font;
        if font_changed {
            preferences.font.validate()?;
        }

        let needs_theme_prepare = preferences.appearance.source != previous.appearance.source
            || preferences.appearance.builtin != previous.appearance.builtin
            || preferences.appearance.mode != previous.appearance.mode;

        let (opacity, rounded_corners, appearance_job) = if needs_theme_prepare {
            let platform_mode = Gds::current().appearance().theme().mode_untracked();
            (
                None,
                None,
                Some((preferences.appearance.clone(), platform_mode)),
            )
        } else if appearance_changed {
            let opacity = (preferences.appearance.content_opacity
                != previous.appearance.content_opacity
                || preferences.appearance.sidebar_opacity != previous.appearance.sidebar_opacity)
                .then_some((
                    preferences.appearance.content_opacity,
                    preferences.appearance.sidebar_opacity,
                ));
            let rounded_corners = (preferences.appearance.rounded_corners
                != previous.appearance.rounded_corners)
                .then_some(preferences.appearance.rounded_corners);
            (opacity, rounded_corners, None)
        } else {
            (None, None, None)
        };

        let font_job = font_changed.then(|| preferences.font.clone());
        let icon_theme =
            (preferences.icon_theme != previous.icon_theme).then(|| preferences.icon_theme.clone());
        let language = (preferences.language != previous.language)
            .then(|| i18n::prepare(preferences.language.unwrap_or_else(i18n::Language::detect)))
            .transpose()?;
        let time_format =
            (preferences.time_format != previous.time_format).then_some(preferences.time_format);
        let animations_enabled = (preferences.animations_enabled != previous.animations_enabled)
            .then(|| preferences.animations_enabled.unwrap_or(true));

        let async_job = (appearance_job.is_some() || font_job.is_some()).then_some(AsyncJob {
            appearance: appearance_job,
            font: font_job,
        });

        Ok(Self {
            opacity,
            rounded_corners,
            icon_theme,
            language,
            time_format,
            animations_enabled,
            async_job,
        })
    }

    pub(super) fn take_async_job(&mut self) -> Option<AsyncJob> {
        self.async_job.take()
    }

    pub(super) fn install_sync(self) {
        let gds = Gds::current();
        if let Some((content, sidebar)) = self.opacity {
            gds.appearance()
                .theme()
                .update_opacity(content, sidebar)
                .expect("validated opacity bounds");
        }
        if let Some(rounded) = self.rounded_corners {
            gds.appearance().theme().update_window_corners(rounded);
        }
        if let Some(icon_theme) = self.icon_theme {
            gds.ui().icon_theme().apply_source(icon_theme);
        }
        if let Some(language) = self.language {
            gds.i18n().install_catalog(language);
        }
        if let Some(time_format) = self.time_format {
            gds::ui::time::apply(time_format);
        }
        if let Some(animations_enabled) = self.animations_enabled {
            gds.appearance().motion().set_enabled(animations_enabled);
        }
    }
}
