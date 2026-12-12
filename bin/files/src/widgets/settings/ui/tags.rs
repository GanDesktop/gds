use gds::i18n;
use gds::ui::ToggleSwitchProps;
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use gds::ui::field::FieldLabelProps;
use gds::ui::settings::{
    self, SettingActionsProps, SettingControlProps, SettingLabelProps, SettingRowProps,
};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, ReadSignal};
use zgui::view::install_stylesheet;
use zgui::{include_css, view};
use zgui_ui_primitives::Binding;

use super::probe::{AsyncProbe, ProbeState};
use super::{Preferences, View};
use crate::entities::tags;

const TAGS_SHEET: &str = "gds-files-settings-tags";
const TAGS_CSS: &str = include_css!("tags.css");

#[derive(Clone, Copy)]
pub(super) struct Probe {
    inner: AsyncProbe<tags::Commands, Result<(), String>>,
}

impl Probe {
    pub(super) fn new(preferences: ReadSignal<Preferences, LocalStorage>) -> Self {
        Self::new_with(preferences, |commands| async move {
            tags::connect(&commands)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    }

    pub(super) fn new_with<F, Fut>(
        preferences: ReadSignal<Preferences, LocalStorage>,
        probe_fn: F,
    ) -> Self
    where
        F: Fn(tags::Commands) -> Fut + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        Self {
            inner: AsyncProbe::new(
                preferences,
                "Settings tags",
                "Check tag backend",
                |p| p.tags.commands.clone(),
                move |commands, _scope, _cancel| probe_fn(commands),
                |error| Err(error.to_string()),
            ),
        }
    }

    pub(super) fn activate(&self) {
        self.inner.activate();
    }

    fn ready(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner
            .with_current(preferences, |state, current| match state {
                ProbeState::Done { key, value: Ok(()) } => key == current,
                _ => false,
            })
    }

    fn ready_untracked(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner
            .with_current_untracked(preferences, |state, current| match state {
                ProbeState::Done { key, value: Ok(()) } => key == current,
                _ => false,
            })
    }

    fn checking(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner.is_checking(preferences)
    }

    #[cfg(test)]
    fn checking_untracked(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner.is_checking_untracked(preferences)
    }

    #[cfg(test)]
    fn state_untracked(&self) -> ProbeState<tags::Commands, Result<(), String>> {
        self.inner.state_untracked()
    }

    fn status(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> String {
        self.inner
            .with_current(preferences, |state, current| match state {
                ProbeState::Idle => i18n::text("tags-checking"),
                ProbeState::Checking(checked) if checked == current => i18n::text("tags-checking"),
                ProbeState::Done { key, value: Ok(()) } if key == current => {
                    i18n::text("tags-ready")
                }
                ProbeState::Done {
                    key,
                    value: Err(error),
                } if key == current => error.clone(),
                _ => i18n::text("tags-unavailable"),
            })
    }
}

impl View {
    pub(super) fn tags_section(&self) -> AnyView {
        install_stylesheet(TAGS_SHEET, TAGS_CSS);
        self.tags.activate();
        let probe = self.tags;
        let preferences = self.preferences;
        let view = self.clone();
        let title_ref = NodeRef::new();

        let enabled = Binding::controlled(
            Signal::derive_local(move || preferences.with(|p| p.tags.enabled)),
            move |enabled: bool| {
                if !enabled || probe.ready_untracked(preferences) {
                    view.apply(|p| p.tags.enabled = enabled);
                }
            },
        );
        let switch_disabled = Signal::derive_local(move || {
            !preferences.with(|p| p.tags.enabled) && !probe.ready(preferences)
        });
        let reset = self.reset(|p| p.tags.enabled, |p, v| p.tags.enabled = v);
        let backend_binding = self.binding(
            |p| p.tags.commands.backend,
            |p, v| p.tags.commands.backend = v,
        );
        let backend = Binding::controlled(
            Signal::derive_local(move || match backend_binding.get().unwrap_or_default() {
                tags::Backend::Baloo => "baloo".to_owned(),
            }),
            move |value: String| {
                if value == "baloo" {
                    backend_binding.write(tags::Backend::Baloo);
                }
            },
        );
        let control_cmd = self.binding(
            |p| p.tags.commands.control.clone(),
            |p, v| p.tags.commands.control = v,
        );
        let kio_cmd = self.binding(
            |p| p.tags.commands.kio_client.clone(),
            |p, v| p.tags.commands.kio_client = v,
        );
        let focus = self.page_focus;
        let commands = AnyView::new(view! {
            column(class = "gds-setting-form") {
                {settings::select_setting(
                    "tags-backend",
                    None,
                    backend,
                    "baloo",
                    &[("baloo", "tags-backend-baloo")],
                    focus,
                )}
                {settings::optional_path_setting(
                    "tags-control-command",
                    Some("tags-command-hint"),
                    control_cmd,
                    None,
                    focus,
                )}
                {settings::optional_path_setting(
                    "tags-kio-command",
                    Some("tags-command-hint"),
                    kio_cmd,
                    None,
                    focus,
                )}
            }
        });

        AnyView::new(view! {
            column(class = "gds-settings-tags") {
                text(class = "gds-settings-tags__title") {{move || i18n::text("tags-title")}}
                SettingRow {
                    SettingLabel {
                        FieldLabel(node_ref = title_ref) {{move || i18n::text("tags-enabled")}}
                    }
                    SettingActions {
                        {reset}
                        SettingControl {
                            ToggleSwitch(
                                checked = enabled,
                                disabled = switch_disabled,
                                labelled_by = Some(title_ref),
                            )
                        }
                    }
                }
                row(class = "gds-settings-tags__probe") {
                    text(class = "gds-settings-tags__status") {{move || probe.status(preferences)}}
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        disabled = Signal::derive_local(move || probe.checking(preferences)),
                        tooltip = Signal::derive_local(|| i18n::text("tags-detect")),
                        on:click = move |_| probe.inner.trigger_refresh(),
                    ) {{move || i18n::text("tags-detect")}}
                }
                {commands}
            }
        })
    }
}

#[cfg(test)]
mod tests;
