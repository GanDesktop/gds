mod summary;

use gds::service::file_inspection::{
    ExternalProbeReport, ExternalThumbnailers, SandboxError, ThumbnailerInfo,
};
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use gds::ui::disclosure::DisclosureProps;
use gds::ui::feedback::tooltip::HintTooltipProps;
use gds::ui::field::FieldLabelProps;
use gds::ui::settings::{
    SettingActionsProps, SettingControlProps, SettingDescriptionProps, SettingLabelProps,
    SettingRowProps,
};
use gds::ui::{IconName, IconProps, ToggleSwitchProps};
use gds::{i18n, service::task_manager};
use tokio_util::sync::CancellationToken;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, ReadSignal, RwSignal};
use zgui::view::install_stylesheet;
use zgui::{css, view};
use zgui_ui_primitives::Binding;

use self::summary::{
    format_entry_tooltip, format_sandbox_error, summarize_all_categories, summarize_entry_formats,
};
use super::probe::{AsyncProbe, ProbeState};
use super::{Preferences, View};
use crate::entities::preferences::ThumbnailerCommands;

const THUMBNAILERS_SHEET: &str = "gds-files-settings-thumbnailers";
const THUMBNAILERS_CSS: &str = css!(
    r#"
    .gds-settings-thumbnailers {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0;
    }

    .gds-settings-thumbnailers__title {
        font-size: var(--gds-text-md, 16px);
        font-weight: 600;
    }

    .gds-settings-thumbnailers__warning {
        display: flex;
        flex-direction: row;
        align-items: flex-start;
        gap: 10px;
        margin: 8px 0 4px;
        padding: 10px 12px;
        border-radius: var(--gds-radius-control, 6px);
        border: 1px solid color-mix(in srgb, var(--gds-warning) 40%, transparent);
        background: color-mix(in srgb, var(--gds-warning) 8%, transparent);
        width: 100%;
        min-width: 0;
        box-sizing: border-box;
    }

    .gds-settings-thumbnailers__warning-icon {
        padding-top: 2px;
        color: var(--gds-warning);
        flex: none;
    }

    .gds-settings-thumbnailers__warning-text {
        flex: 1 1 0%;
        min-width: 0;
        white-space: normal;
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-foreground);
    }

    .gds-settings-thumbnailers__probe {
        display: flex;
        flex-direction: row;
        align-items: flex-start;
        gap: 12px;
        padding: 12px 0;
    }

    .gds-settings-thumbnailers__status {
        flex: 1 1 0%;
        min-width: 0;
        white-space: normal;
        color: var(--gds-muted-foreground);
    }

    .gds-settings-thumbnailers__disclosure {
        margin-top: 8px;
        width: 100%;
        min-width: 0;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background-color: var(--gds-control);
        color: var(--gds-control-foreground);
        overflow: hidden;
        box-sizing: border-box;
    }

    .gds-settings-thumbnailers__disclosure > .gds-disclosure__trigger {
        width: 100%;
        min-height: 40px;
        padding: 8px 14px;
        gap: 8px;
        border-radius: 0;
        box-sizing: border-box;
    }

    .gds-settings-thumbnailers__disclosure-header {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        flex: 1 1 0%;
        min-width: 0;
    }

    .gds-settings-thumbnailers__disclosure-title {
        font-size: var(--gds-text-sm, 14px);
        font-weight: 500;
        color: var(--gds-foreground);
        flex: none;
    }

    .gds-settings-thumbnailers__count {
        font-size: var(--gds-text-xs, 12px);
        font-variant-numeric: tabular-nums;
        padding: 1px 7px;
        border-radius: 999px;
        background-color: color-mix(in srgb, var(--gds-foreground) 10%, transparent);
        color: var(--gds-muted-foreground);
        flex: none;
    }

    .gds-settings-thumbnailers__categories {
        flex: 1 1 0%;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        text-align: right;
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }

    .gds-settings-thumbnailers__rows {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0;
        border-top: 1px solid var(--gds-border);
    }

    .gds-settings-thumbnailers__rows > *:not(:first-child) {
        border-top: 1px solid color-mix(in srgb, var(--gds-border) 65%, transparent);
    }

    .gds-settings-thumbnailers__rows > .zui-tooltip__trigger {
        display: flex;
        width: 100%;
        min-width: 0;
    }

    .gds-settings-thumbnailers__entry {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        width: 100%;
        min-height: 36px;
        padding: 7px 14px;
        min-width: 0;
        box-sizing: border-box;
    }

    .gds-settings-thumbnailers__entry:hover {
        background-color: var(--gds-hover);
    }

    .gds-settings-thumbnailers__entry-identity {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        min-width: 0;
        flex: 0 1 auto;
    }

    .gds-settings-thumbnailers__entry-name {
        font-size: var(--gds-text-sm, 14px);
        font-weight: 500;
        color: var(--gds-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        min-width: 0;
    }

    .gds-settings-thumbnailers__entry-badge {
        font-size: var(--gds-text-xs, 12px);
        padding: 1px 6px;
        border-radius: 4px;
        background-color: color-mix(in srgb, var(--gds-primary) 14%, transparent);
        color: var(--gds-primary);
        flex: none;
    }

    .gds-settings-thumbnailers__entry-summary {
        flex: 1 1 0%;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        text-align: right;
    }
    "#
);

#[derive(Clone, Copy)]
pub(super) struct Probe {
    inner: AsyncProbe<ThumbnailerCommands, ExternalProbeReport>,
    discovered_open: RwSignal<bool, LocalStorage>,
}

impl Probe {
    pub(super) fn new(preferences: ReadSignal<Preferences, LocalStorage>) -> Self {
        Self::new_with(preferences, |commands, scope, cancel| async move {
            ExternalThumbnailers::probe_report_in(&scope, commands.bwrap.as_deref(), &cancel).await
        })
    }

    pub(super) fn new_with<F, Fut>(
        preferences: ReadSignal<Preferences, LocalStorage>,
        probe_fn: F,
    ) -> Self
    where
        F: Fn(ThumbnailerCommands, task_manager::Scope, CancellationToken) -> Fut + 'static,
        Fut: std::future::Future<Output = ExternalProbeReport> + Send + 'static,
    {
        Self {
            inner: AsyncProbe::new(
                preferences,
                "Settings external thumbnailers",
                "Check external thumbnailers",
                |p| p.thumbnailers.commands.clone(),
                probe_fn,
                |error| ExternalProbeReport {
                    discovered: Vec::new(),
                    mime_count: 0,
                    sandbox: Err(SandboxError::ProbeFailed(error.to_string())),
                },
            ),
            discovered_open: RwSignal::new_local(false),
        }
    }

    #[cfg(test)]
    pub(super) fn seeded(commands: ThumbnailerCommands, report: ExternalProbeReport) -> Self {
        Self {
            inner: AsyncProbe::seeded(|p| p.thumbnailers.commands.clone(), commands, report),
            discovered_open: RwSignal::new_local(false),
        }
    }

    pub(super) fn activate(&self) {
        self.inner.activate();
    }

    fn bwrap_ready(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner
            .with_current(preferences, |state, current| match state {
                ProbeState::Done {
                    key,
                    value: ExternalProbeReport { sandbox: Ok(_), .. },
                } => key == current,
                _ => false,
            })
    }

    fn bwrap_ready_untracked(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner
            .with_current_untracked(preferences, |state, current| match state {
                ProbeState::Done {
                    key,
                    value: ExternalProbeReport { sandbox: Ok(_), .. },
                } => key == current,
                _ => false,
            })
    }

    fn can_enable(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        let use_bwrap = preferences.with(|p| p.thumbnailers.use_bwrap);
        !use_bwrap || self.bwrap_ready(preferences)
    }

    fn can_enable_untracked(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        let use_bwrap = preferences.with_untracked(|p| p.thumbnailers.use_bwrap);
        !use_bwrap || self.bwrap_ready_untracked(preferences)
    }

    fn checking(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner.is_checking(preferences)
    }

    #[cfg(test)]
    fn checking_untracked(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> bool {
        self.inner.is_checking_untracked(preferences)
    }

    #[cfg(test)]
    fn state_untracked(&self) -> ProbeState<ThumbnailerCommands, ExternalProbeReport> {
        self.inner.state_untracked()
    }

    fn status(&self, preferences: ReadSignal<Preferences, LocalStorage>) -> String {
        let use_bwrap = preferences.with(|p| p.thumbnailers.use_bwrap);
        self.inner
            .with_current(preferences, |state, current| match state {
                ProbeState::Idle => i18n::text("thumbnailers-checking"),
                ProbeState::Checking(checked) if checked == current => {
                    i18n::text("thumbnailers-checking")
                }
                ProbeState::Done {
                    key,
                    value:
                        ExternalProbeReport {
                            sandbox,
                            discovered,
                            ..
                        },
                } if key == current => {
                    if !use_bwrap {
                        if discovered.is_empty() {
                            i18n::text("thumbnailers-unsandboxed-empty")
                        } else {
                            gds::t!(
                                "thumbnailers-unsandboxed-ready",
                                count = discovered.len() as i64
                            )
                        }
                    } else {
                        match sandbox {
                            Ok(_) if discovered.is_empty() => {
                                i18n::text("thumbnailers-ready-empty")
                            }
                            Ok(_) => {
                                gds::t!("thumbnailers-ready", count = discovered.len() as i64)
                            }
                            Err(error) => format_sandbox_error(error),
                        }
                    }
                }
                _ => i18n::text("thumbnailers-unavailable"),
            })
    }

    fn discovered(
        &self,
        preferences: ReadSignal<Preferences, LocalStorage>,
    ) -> Vec<ThumbnailerInfo> {
        self.inner
            .with_current(preferences, |state, current| match state {
                ProbeState::Done { key, value } if key == current => value.discovered.clone(),
                _ => Vec::new(),
            })
    }
}

impl View {
    pub(super) fn thumbnailers_section(&self) -> AnyView {
        install_stylesheet(THUMBNAILERS_SHEET, THUMBNAILERS_CSS);
        self.thumbnailers.activate();
        let probe = self.thumbnailers;
        let preferences = self.preferences;
        let view_enabled = self.clone();
        let view_sandbox = self.clone();
        let enabled_ref = NodeRef::new();
        let sandbox_ref = NodeRef::new();
        let list_open = self.thumbnailers.discovered_open;

        let enabled = Binding::controlled(
            Signal::derive_local(move || preferences.with(|p| p.thumbnailers.enabled)),
            move |enabled: bool| {
                if !enabled || probe.can_enable_untracked(preferences) {
                    view_enabled.apply(|p| p.thumbnailers.enabled = enabled);
                }
            },
        );
        let enabled_disabled = Signal::derive_local(move || {
            !preferences.with(|p| p.thumbnailers.enabled) && !probe.can_enable(preferences)
        });
        let default_enabled = Preferences::default().thumbnailers.enabled;
        let view_reset_enabled = self.clone();
        let reset_enabled = self.reset_button(
            Signal::derive_local(move || {
                preferences.with(|p| p.thumbnailers.enabled) != default_enabled
                    && (!default_enabled || probe.can_enable(preferences))
            }),
            None,
            move || {
                if !default_enabled || probe.can_enable_untracked(preferences) {
                    view_reset_enabled.apply(|p| p.thumbnailers.enabled = default_enabled);
                }
            },
        );

        let use_bwrap = Binding::controlled(
            Signal::derive_local(move || preferences.with(|p| p.thumbnailers.use_bwrap)),
            move |use_bwrap: bool| {
                if !use_bwrap || ExternalThumbnailers::BWRAP_SUPPORTED {
                    view_sandbox.apply(|p| p.thumbnailers.use_bwrap = use_bwrap);
                }
            },
        );
        let sandbox_disabled = Signal::derive_local(move || {
            !preferences.with(|p| p.thumbnailers.use_bwrap)
                && !ExternalThumbnailers::BWRAP_SUPPORTED
        });
        let reset_sandbox = self.reset(
            |p| p.thumbnailers.use_bwrap,
            |p, v| p.thumbnailers.use_bwrap = v,
        );

        let commands = ExternalThumbnailers::BWRAP_SUPPORTED.then(|| {
            self.subform(
                |p| p.thumbnailers.commands.clone(),
                |p, v| p.thumbnailers.commands = v,
            )
            .view()
        });

        AnyView::new(view! {
            column(class = "gds-settings-thumbnailers") {
                text(class = "gds-settings-thumbnailers__title") {{move || i18n::text("thumbnailers-title")}}
                SettingRow {
                    SettingLabel {
                        FieldLabel(node_ref = enabled_ref) {{move || i18n::text("thumbnailers-enabled")}}
                        SettingDescription {{move || i18n::text("thumbnailers-enabled-help")}}
                    }
                    SettingActions {
                        {reset_enabled}
                        SettingControl {
                            ToggleSwitch(
                                checked = enabled,
                                disabled = enabled_disabled,
                                labelled_by = Some(enabled_ref),
                            )
                        }
                    }
                }
                SettingRow {
                    SettingLabel {
                        FieldLabel(node_ref = sandbox_ref) {{move || i18n::text("thumbnailers-use-bwrap")}}
                        SettingDescription {{move || {
                            if ExternalThumbnailers::BWRAP_SUPPORTED {
                                i18n::text("thumbnailers-use-bwrap-help")
                            } else {
                                i18n::text("thumbnailers-use-bwrap-unsupported-help")
                            }
                        }}}
                    }
                    SettingActions {
                        {reset_sandbox}
                        SettingControl {
                            ToggleSwitch(
                                checked = use_bwrap,
                                disabled = sandbox_disabled,
                                labelled_by = Some(sandbox_ref),
                            )
                        }
                    }
                }
                {move || {
                    (!preferences.with(|p| p.thumbnailers.use_bwrap)).then(|| {
                        let key = if ExternalThumbnailers::BWRAP_SUPPORTED {
                            "thumbnailers-unsandboxed-warning"
                        } else {
                            "thumbnailers-unsandboxed-warning-non-linux"
                        };
                        AnyView::new(view! {
                            row(class = "gds-settings-thumbnailers__warning") {
                                box(class = "gds-settings-thumbnailers__warning-icon") {
                                    Icon(name = IconName::TriangleAlert, size = 16.0)
                                }
                                text(class = "gds-settings-thumbnailers__warning-text") {
                                    {move || i18n::text(key)}
                                }
                            }
                        })
                    })
                }}
                row(class = "gds-settings-thumbnailers__probe") {
                    text(class = "gds-settings-thumbnailers__status") {{move || probe.status(preferences)}}
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        disabled = Signal::derive_local(move || probe.checking(preferences)),
                        tooltip = Signal::derive_local(|| i18n::text("thumbnailers-detect")),
                        on:click = move |_| probe.inner.trigger_refresh(),
                    ) {{move || i18n::text("thumbnailers-detect")}}
                }
                {commands}
                {move || {
                    let entries = probe.discovered(preferences);
                    (!entries.is_empty()).then(|| {
                        let count = entries.len().to_string();
                        let header_entries = entries.clone();
                        let open_binding = Binding::controlled(
                            Signal::derive_local(move || list_open.get()),
                            move |next: bool| list_open.set(next),
                        );
                        AnyView::new(view! {
                            Disclosure(
                                open = open_binding,
                                show_icon = true,
                                class = "gds-settings-thumbnailers__disclosure",
                                header = move || AnyView::new(view! {
                                    row(class = "gds-settings-thumbnailers__disclosure-header") {
                                        text(class = "gds-settings-thumbnailers__disclosure-title") {
                                            {move || i18n::text("thumbnailers-discovered")}
                                        }
                                        text(class = "gds-settings-thumbnailers__count") {{count}}
                                        text(class = "gds-settings-thumbnailers__categories") {
                                            {move || summarize_all_categories(&header_entries)}
                                        }
                                    }
                                }),
                                content = move || {
                                    let rows = entries
                                        .into_iter()
                                        .map(|entry| {
                                            let name = entry.id.clone();
                                            let user_override = entry.user_override;
                                            let summary_mimes = entry.mime_types.clone();
                                            let tooltip = Signal::derive_local(move || {
                                                format_entry_tooltip(&entry)
                                            });
                                            AnyView::new(view! {
                                                HintTooltip(text = tooltip) {
                                                    row(class = "gds-settings-thumbnailers__entry") {
                                                        row(class = "gds-settings-thumbnailers__entry-identity") {
                                                            text(class = "gds-settings-thumbnailers__entry-name") {{name}}
                                                            {user_override.then(|| AnyView::new(view! {
                                                                text(class = "gds-settings-thumbnailers__entry-badge") {
                                                                    {move || i18n::text("thumbnailers-user-badge")}
                                                                }
                                                            }))}
                                                        }
                                                        text(class = "gds-settings-thumbnailers__entry-summary") {
                                                            {move || summarize_entry_formats(&summary_mimes)}
                                                        }
                                                    }
                                                }
                                            })
                                        })
                                        .collect::<Vec<_>>();
                                    AnyView::new(view! {
                                        column(class = "gds-settings-thumbnailers__rows") {
                                            {rows}
                                        }
                                    })
                                },
                            )
                        })
                    })
                }}
            }
        })
    }
}

#[cfg(test)]
mod tests;
