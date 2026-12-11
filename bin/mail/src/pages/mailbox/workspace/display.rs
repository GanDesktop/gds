//! Device-wide appearance, language and the regional presentation of dates.
use super::{controls, text};
use crate::features::workspace::display::{Palette, Preferences, Update};
use gds::{
    appearance::typography,
    i18n::Language,
    ui::{settings::SettingsColumnProps, time::Format},
};
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Panel {
    pub(super) prefs: Preferences,
    zone: RwSignal<String, LocalStorage>,
    error: RwSignal<String, LocalStorage>,
}

impl Panel {
    pub(super) fn new(prefs: Preferences) -> Self {
        Self {
            prefs,
            zone: RwSignal::new_local(String::new()),
            error: RwSignal::new_local(String::new()),
        }
    }
    pub(super) fn refresh(self) {
        self.zone.set(
            self.prefs
                .current_untracked()
                .zone
                .map(|z| z.to_string())
                .unwrap_or_default(),
        );
        self.error.set(String::new());
    }
    fn save(self, change: Update) {
        match self.prefs.update(change) {
            Ok(()) => self.error.set(String::new()),
            Err(e) => self.error.set(e.to_string()),
        }
    }

    fn set_zone(self) {
        let input = self.zone.get_untracked();
        let name = input.trim();
        if name.is_empty() {
            self.save(Update::Zone(None));
        } else if let Ok(zone) = name.parse::<chrono_tz::Tz>() {
            self.save(Update::Zone(Some(zone)));
        } else {
            self.error.set(text("mail-display-zone-invalid"));
        }
    }

    pub(super) fn view(self) -> AnyView {
        AnyView::new(view! {
            SettingsColumn {
                {controls::choice(
                    "mail-display-language",
                    [(None, "mail-display-system"), (Some(Language::Chinese), "mail-display-chinese"), (Some(Language::English), "mail-display-english")],
                    move || self.prefs.current().language, move |v| self.save(Update::Language(v)),
                )}
                {controls::choice(
                    "mail-display-palette",
                    [(Palette::System, "mail-display-system"), (Palette::Light, "mail-display-light"), (Palette::Dark, "mail-display-dark"), (Palette::Contrast, "mail-display-contrast")],
                    move || self.prefs.current().palette, move |v| self.save(Update::Palette(v)),
                )}
                {controls::adjust("mail-display-font", move || self.prefs.current().font_size, typography::MIN_SIZE as u16..=typography::MAX_SIZE as u16, 2, " px", move |v| self.save(Update::Font(v)))}
                {controls::choice(
                    "mail-display-region",
                    [(None, "mail-display-follow-language"), (Some(Language::Chinese), "mail-display-region-cn"), (Some(Language::English), "mail-display-region-us")],
                    move || self.prefs.current().region, move |v| self.save(Update::Region(v)),
                )}
                {controls::choice(
                    "mail-column-date", [(Format::Relative, "mail-display-relative"), (Format::Absolute, "mail-display-absolute")],
                    move || self.prefs.current().dates, move |v| self.save(Update::Dates(v)),
                )}
                {controls::entry("mail-display-zone", Some("mail-display-zone-example"), self.zone, move || self.set_zone())}
                text(class="gds-setting-group", a11y:role=Role::Status) {{move || self.prefs.precise(std::time::SystemTime::now())}}
                {move || (!self.error.get().is_empty()).then(|| view! {
                    text(class="gds-setting-error", a11y:role=Role::Alert) {{move || self.error.get()}}
                })}
            }
        })
    }
}
