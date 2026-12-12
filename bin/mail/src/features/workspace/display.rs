//! Apply the same catalogue, theme and date preferences to every native mail window.
pub(crate) use crate::entities::workspace::display::{Display, Update};
use anyhow::Result;
use gds::{app::Gds, ui::time};
use std::time::SystemTime;
use zgui::prelude::*;

/// Display settings shared by the windows belonging to one mail application.
#[derive(Clone, Copy)]
pub(crate) struct Preferences(RwSignal<Display, LocalStorage>);

pub(crate) fn load() -> Result<Display> {
    super::store()?.display()
}

impl Preferences {
    pub(crate) fn new(prefs: Display) -> Self {
        Self(RwSignal::new_local(prefs))
    }

    pub(crate) fn current(self) -> Display {
        self.0.get()
    }

    pub(crate) fn current_untracked(self) -> Display {
        self.0.get_untracked()
    }

    pub(crate) fn update(self, change: Update) -> Result<()> {
        let prefs = super::store()?.update_display(change)?;
        let previous = self.current_untracked();
        apply(&Gds::current(), &previous, &prefs)?;
        self.0.set(prefs);
        Ok(())
    }

    pub(crate) fn precise(self, value: SystemTime) -> String {
        self.current().precise(value)
    }

    pub(crate) fn epoch(self, seconds: i64) -> String {
        chrono::DateTime::from_timestamp(seconds, 0)
            .map(|value| self.precise(value.into()))
            .unwrap_or_default()
    }

    pub(crate) fn setup_timestamps(self) {
        time::TimestampFormatter::provide(
            move |format, value, now| self.current().timestamp(format, value, now),
            move |value| self.precise(value),
        );
    }
}

fn apply(gds: &Gds, old: &Display, next: &Display) -> Result<()> {
    if old.palette != next.palette || old.appearance != next.appearance {
        let prefs = next.theme();
        let theme = gds.appearance().theme();
        let desktop = gds.appearance().desktop().snapshot();
        let prepared = prefs
            .prepare_for_desktop(&desktop, None)
            .or_else(|_| prefs.builtin_fallback().prepare_for_desktop(&desktop, None))?;
        theme.adopt_hot_reload(&prepared);
        theme.install(prepared)?;
    }
    if old.font_size != next.font_size || old.typography != next.typography {
        gds.appearance().typography().apply(&next.font())?;
    }
    if old.animations_enabled != next.animations_enabled {
        gds.appearance()
            .motion()
            .set_enabled(next.animations_enabled.unwrap_or(true));
    }
    if old.dates != next.dates {
        time::apply(next.dates);
    }
    if gds.i18n().language_untracked() != next.language() {
        gds.i18n()
            .install_catalog(crate::shared::i18n::catalog(next.language())?);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
