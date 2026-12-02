use gds::i18n;
use gds::ui::ToggleSwitchProps;
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use gds::ui::field::FieldLabelProps;
use gds::ui::settings::{
    SettingActionsProps, SettingControlProps, SettingLabelProps, SettingRowProps,
};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, ReadSignal};
use zgui::view::install_stylesheet;
use zgui::{css, view};
use zgui_ui_primitives::Binding;

use super::probe::{AsyncProbe, ProbeState};
use super::{Preferences, View};
use crate::entities::tags;

const TAGS_SHEET: &str = "gds-files-settings-tags";
const TAGS_CSS: &str = css!(
    r#"
    .gds-settings-tags {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0;
    }

    .gds-settings-tags__title {
        font-size: var(--gds-text-md, 16px);
        font-weight: 600;
    }

    .gds-settings-tags__probe {
        display: flex;
        flex-direction: row;
        align-items: flex-start;
        gap: 12px;
        padding: 12px 0;
    }

    .gds-settings-tags__status {
        flex: 1 1 0%;
        min-width: 0;
        white-space: normal;
        color: var(--gds-muted-foreground);
    }
    "#
);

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
        let commands = self
            .subform(|p| p.tags.commands.clone(), |p, v| p.tags.commands = v)
            .view();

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
