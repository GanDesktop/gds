//! Device-wide appearance (reusing GDS AppearanceEditor), language, region, and timezone settings.
use super::text;
use crate::features::workspace::display::{Preferences, Update};
use gds::{
    i18n::Language,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{FieldLabelProps, InputFieldProps},
        settings::{
            SettingActionsProps, SettingControlProps, SettingLabelProps, SettingRowProps,
            SettingsColumnProps,
            appearance::{AppearanceEditor, Themes},
            reset_button,
        },
        time::Format,
    },
};
use zgui::prelude::*;
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
pub(super) struct Panel {
    pub(super) prefs: Preferences,
    themes: StoredValue<Themes, LocalStorage>,
    zone: RwSignal<String, LocalStorage>,
    error: RwSignal<String, LocalStorage>,
}

pub(super) fn select_row<T: Copy + PartialEq + 'static, const N: usize>(
    label: &'static str,
    options: [(T, &'static str); N],
    default: T,
    focus: NodeRef,
    read: impl Fn() -> T + Copy + 'static,
    write: impl Fn(T) + Copy + 'static,
) -> AnyView {
    let binding = Binding::controlled(
        Signal::derive_local(move || {
            let current = read();
            options
                .iter()
                .find(|(v, _)| *v == current)
                .map(|(_, key)| (*key).to_owned())
                .unwrap_or_default()
        }),
        move |next: String| {
            if let Some((v, _)) = options.iter().find(|(_, key)| *key == next) {
                write(*v);
            }
        },
    );
    let modified = Signal::derive_local(move || read() != default);
    let reset = reset_button(modified, focus, None, move || write(default));
    AnyView::new(view! {
        SettingRow {
            SettingLabel { FieldLabel {{text(label)}} }
            SettingActions {
                {reset}
                SettingControl {
                    Select(value = binding) {
                        SelectTrigger(label = text(label)) { SelectValue() }
                        SelectContent {
                            {options.map(|(_, key)| {
                                let title = text(key);
                                AnyView::new(view! { SelectItem(value = key, text = title.clone()) {{title}} })
                            }).into_iter().collect::<Vec<_>>()}
                        }
                    }
                }
            }
        }
    })
}

pub(super) fn entry_row(
    label: &'static str,
    placeholder: Option<&'static str>,
    value: RwSignal<String, LocalStorage>,
    apply: impl Fn() + Copy + 'static,
) -> AnyView {
    let binding = Binding::controlled(Signal::derive_local(move || value.get()), move |v| {
        value.set(v)
    });
    AnyView::new(view! {
        SettingRow {
            SettingLabel { FieldLabel {{text(label)}} }
            SettingActions {
                SettingControl {
                    row(class = "mail-settings-entry") {
                        InputField(
                            class = "mail-settings-input",
                            label = text(label),
                            placeholder = placeholder.map(text).unwrap_or_default(),
                            compact = true,
                            value = binding,
                            on:key_down = move |event| {
                                if !event.repeat
                                    && event.key == zgui::vocab::Key::Named(zgui::vocab::NamedKey::Enter)
                                {
                                    event.prevent_default();
                                    event.stop_propagation();
                                    apply();
                                }
                            },
                        )
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, on:click = move |_| apply()) {{text("mail-work-apply")}}
                    }
                }
            }
        }
    })
}

impl Panel {
    pub(super) fn new(prefs: Preferences) -> Self {
        let initial_source = prefs.current_untracked().theme().source;
        Self {
            prefs,
            themes: StoredValue::new_local(Themes::new(&initial_source)),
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
        self.themes.with_value(Themes::refresh);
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

    pub(super) fn appearance_view(self, focus: NodeRef) -> AnyView {
        let appearance = Binding::controlled(
            Signal::derive_local(move || self.prefs.current().theme()),
            move |next| self.save(Update::Appearance(next)),
        );
        let font = Binding::controlled(
            Signal::derive_local(move || self.prefs.current().font()),
            move |next| self.save(Update::Typography(next)),
        );
        let animations = Binding::controlled(
            Signal::derive_local(move || self.prefs.current().animations_enabled),
            move |next| self.save(Update::Animations(next)),
        );
        let themes = self.themes.get_value();
        AppearanceEditor::new(appearance, font, animations, themes, focus).view()
    }

    pub(super) fn general_view(self, focus: NodeRef) -> AnyView {
        AnyView::new(view! {
            SettingsColumn {
                {select_row(
                    "mail-display-language",
                    [
                        (None, "mail-display-system"),
                        (Some(Language::Chinese), "mail-display-chinese"),
                        (Some(Language::English), "mail-display-english"),
                    ],
                    None,
                    focus,
                    move || self.prefs.current().language,
                    move |v| self.save(Update::Language(v)),
                )}
                {select_row(
                    "mail-display-region",
                    [
                        (None, "mail-display-follow-language"),
                        (Some(Language::Chinese), "mail-display-region-cn"),
                        (Some(Language::English), "mail-display-region-us"),
                    ],
                    None,
                    focus,
                    move || self.prefs.current().region,
                    move |v| self.save(Update::Region(v)),
                )}
                {select_row(
                    "mail-column-date",
                    [
                        (Format::Relative, "mail-display-relative"),
                        (Format::Absolute, "mail-display-absolute"),
                    ],
                    Format::Relative,
                    focus,
                    move || self.prefs.current().dates,
                    move |v| self.save(Update::Dates(v)),
                )}
                {entry_row("mail-display-zone", Some("mail-display-zone-example"), self.zone, move || self.set_zone())}
                text(class = "gds-setting-description", a11y:role = Role::Status) {{move || self.prefs.precise(std::time::SystemTime::now())}}
                {move || (!self.error.get().is_empty()).then(|| view! {
                    text(class = "gds-setting-error", a11y:role = Role::Alert) {{move || self.error.get()}}
                })}
            }
        })
    }
}
