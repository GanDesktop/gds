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

pub(super) struct ThemeJob {
    appearance: theme::Appearance,
    desktop: gds::appearance::DesktopSnapshot,
}

impl ThemeJob {
    pub(super) fn run(self, cancel: &CancellationToken) -> Result<PreparedTheme, Error> {
        if cancel.is_cancelled() {
            return Err(theme::Error::Cancelled.into());
        }
        let palette = self
            .appearance
            .prepare_for_desktop(&self.desktop, Some(cancel))?;
        Ok(PreparedTheme {
            palette,
            desktop: self.desktop,
        })
    }
}

pub(super) struct PreparedTheme {
    palette: theme::Prepared,
    desktop: gds::appearance::DesktopSnapshot,
}

impl PreparedTheme {
    pub(super) fn appearance(&self) -> &theme::Appearance {
        self.palette.appearance()
    }

    /// Install the prepared palette while re-applying any synchronous opacity or
    /// corner edits accepted after this job began preparing.
    pub(super) fn install(self, content_opacity: f32, sidebar_opacity: f32, rounded_corners: bool) {
        let gds = Gds::current();
        let theme = gds.appearance().theme();
        let prepared = self.palette.appearance();
        let opacity_changed = content_opacity != prepared.content_opacity
            || sidebar_opacity != prepared.sidebar_opacity;
        let corners_changed = rounded_corners != prepared.rounded_corners;
        theme.adopt_hot_reload(&self.palette);
        if self.desktop == gds.appearance().desktop().snapshot() {
            theme
                .install(self.palette)
                .expect("prepared theme has valid opacity");
            if opacity_changed {
                theme
                    .update_opacity(content_opacity, sidebar_opacity)
                    .expect("validated opacity bounds");
            }
            if corners_changed {
                theme.update_window_corners(rounded_corners);
            }
        } else {
            if opacity_changed {
                theme
                    .update_opacity(content_opacity, sidebar_opacity)
                    .expect("validated opacity bounds");
            }
            if corners_changed {
                theme.update_window_corners(rounded_corners);
            }
            // Desktop settings changed while this job was reading the palette.
            theme.refresh();
        }
    }
}

pub(super) struct FontJob {
    preferences: typography::Preferences,
}

impl FontJob {
    pub(super) fn run(self, cancel: &CancellationToken) -> Result<PreparedFont, Error> {
        if cancel.is_cancelled() {
            return Err(theme::Error::Cancelled.into());
        }
        let resolved = self.preferences.resolve()?;
        Ok(PreparedFont {
            resolved,
            preferences: self.preferences,
        })
    }
}

pub(super) struct PreparedFont {
    resolved: typography::Resolved,
    preferences: typography::Preferences,
}

impl PreparedFont {
    pub(super) fn preferences(&self) -> &typography::Preferences {
        &self.preferences
    }

    pub(super) fn install(self) {
        Gds::current()
            .appearance()
            .typography()
            .install_resolved(self.resolved);
    }
}

struct OpacityUpdate {
    content: f32,
    sidebar: f32,
}

pub(super) struct SyncPrepared {
    opacity: Option<OpacityUpdate>,
    rounded_corners: Option<bool>,
    icon_theme: Option<icon_theme::Source>,
    language: Option<gds::i18n::Catalog>,
    time_format: Option<gds::ui::time::Format>,
    animations_enabled: Option<bool>,
    theme_job: Option<ThemeJob>,
    font_job: Option<FontJob>,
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

        let theme_job = needs_theme_prepare.then(|| ThemeJob {
            appearance: preferences.appearance.clone(),
            desktop: Gds::current().appearance().desktop().snapshot(),
        });
        let opacity = (preferences.appearance.content_opacity
            != previous.appearance.content_opacity
            || preferences.appearance.sidebar_opacity != previous.appearance.sidebar_opacity)
            .then_some(OpacityUpdate {
                content: preferences.appearance.content_opacity,
                sidebar: preferences.appearance.sidebar_opacity,
            });
        let rounded_corners = (preferences.appearance.rounded_corners
            != previous.appearance.rounded_corners)
            .then_some(preferences.appearance.rounded_corners);

        let font_job = font_changed.then(|| FontJob {
            preferences: preferences.font.clone(),
        });
        let icon_theme =
            (preferences.icon_theme != previous.icon_theme).then(|| preferences.icon_theme.clone());
        let language = (preferences.language != previous.language)
            .then(|| i18n::prepare(preferences.language.unwrap_or_else(i18n::Language::detect)))
            .transpose()?;
        let time_format =
            (preferences.time_format != previous.time_format).then_some(preferences.time_format);
        let animations_enabled = (preferences.animations_enabled != previous.animations_enabled)
            .then(|| preferences.animations_enabled.unwrap_or(true));

        Ok(Self {
            opacity,
            rounded_corners,
            icon_theme,
            language,
            time_format,
            animations_enabled,
            theme_job,
            font_job,
        })
    }

    pub(super) fn take_theme_job(&mut self) -> Option<ThemeJob> {
        self.theme_job.take()
    }

    pub(super) fn take_font_job(&mut self) -> Option<FontJob> {
        self.font_job.take()
    }

    pub(super) fn install_sync(self) {
        let gds = Gds::current();
        if let Some(OpacityUpdate { content, sidebar }) = self.opacity {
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
