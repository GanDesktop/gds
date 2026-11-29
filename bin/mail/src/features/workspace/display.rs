//! Apply the same catalogue, theme and date preferences to every native mail window.
pub(crate) use crate::entities::workspace::display::{Display, Palette, Update};
use anyhow::Result;
use gds::{app::Gds, appearance::typography, ui::time};
use std::{cell::Cell, time::SystemTime};
use zgui::prelude::*;

thread_local! {
    // Native document windows can own separate reactive roots on the process UI thread.
    static CURRENT: Cell<Option<RwSignal<Display,LocalStorage>>> = const { Cell::new(None) };
}

pub(crate) fn load() -> Result<Display> {
    super::store()?.display()
}
pub(crate) fn install(prefs: Display) -> Result<()> {
    let state = RwSignal::new_local(prefs);
    CURRENT.set(Some(state));
    zgui::reactive::on_cleanup_local(|| CURRENT.set(None));
    apply(None, prefs)
}
pub(crate) fn current() -> Display {
    CURRENT.get().and_then(|s| s.try_get()).unwrap_or_default()
}
pub(crate) fn current_untracked() -> Display {
    CURRENT
        .get()
        .and_then(|s| s.try_get_untracked())
        .unwrap_or_default()
}
pub(crate) fn update(change: Update) -> Result<()> {
    let prefs = super::store()?.update_display(change)?;
    let previous = CURRENT.get().and_then(|s| s.try_get_untracked());
    apply(previous, prefs)?;
    if let Some(s) = CURRENT.get() {
        s.set(prefs);
    }
    Ok(())
}
fn apply(old: Option<Display>, next: Display) -> Result<()> {
    let gds = Gds::current();
    if old.is_none_or(|s| s.palette != next.palette) {
        let prefs = next.theme();
        let theme = gds.appearance().theme();
        let platform = gds::app::appearance::Theme::platform_mode();
        let prepared = prefs
            .prepare(platform)
            .or_else(|_| prefs.builtin_fallback().prepare(platform))?;
        theme.adopt_hot_reload(&prepared);
        theme.install(prepared)?;
    }
    if old.is_none_or(|s| s.font_size != next.font_size) {
        gds.appearance()
            .typography()
            .apply(&typography::Preferences {
                size: f32::from(next.font_size),
                ..Default::default()
            })?;
    }
    if old.is_none_or(|s| s.dates != next.dates) {
        time::apply(next.dates);
    }
    if gds.i18n().language_untracked() != next.language() {
        gds.i18n()
            .install_catalog(crate::shared::i18n::catalog(next.language())?);
    }
    Ok(())
}
pub(crate) fn setup_timestamps() {
    zgui::reactive::provide_local_context(time::TimestampFormatter {
        presentation: |format, value, now| current().timestamp(format, value, now),
        precise,
    });
}
pub(crate) fn precise(value: SystemTime) -> String {
    current().precise(value)
}
pub(crate) fn epoch(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|value| precise(value.into()))
        .unwrap_or_default()
}
