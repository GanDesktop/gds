use std::path::PathBuf;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, on_cleanup_local};
use zgui::view;
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

use super::{
    NumberControlProps, NumberRange, SettingActionsProps, SettingControlProps,
    SettingDescriptionProps, SettingLabelProps, SettingResetProps, SettingRowProps,
};
use crate::{
    app::Gds,
    i18n::{self, Language},
    ui::{
        IconButtonProps, IconName, ToggleSwitchProps,
        field::{
            FieldLabelProps, InputFieldProps, SearchChoiceFieldProps, SearchOption,
            TextareaFieldProps,
        },
        tooltip::HintTooltipProps,
    },
};

pub fn reset_button(
    modified: Signal<bool, LocalStorage>,
    focus: NodeRef,
    testid: Option<&'static str>,
    reset: impl Fn() + Clone + 'static,
) -> AnyView {
    reset_button_disabled(modified, Signal::stored_local(false), focus, testid, reset)
}

fn reset_button_disabled(
    modified: Signal<bool, LocalStorage>,
    disabled: Signal<bool, LocalStorage>,
    focus: NodeRef,
    testid: Option<&'static str>,
    reset: impl Fn() + Clone + 'static,
) -> AnyView {
    AnyView::new(view! {
        SettingReset {
            {move || {
                let reset = reset.clone();
                modified.get().then(|| view! {
                    IconButton(
                        icon = IconName::RotateCcw,
                        label = Signal::derive_local(|| i18n::text("settings-reset-default")),
                        disabled = disabled,
                        attr:data-testid = testid.map(str::to_owned),
                        on:click = move |_| {
                            if !disabled.get_untracked() {
                                reset();
                                focus.focus();
                            }
                        },
                    )
                }.into_view())
            }}
        }
    })
}

fn field_row(
    label: &'static str,
    help: Option<&'static str>,
    error: Option<Signal<Option<String>, LocalStorage>>,
    title: NodeRef,
    reset: AnyView,
    control: AnyView,
) -> AnyView {
    let title = AnyView::new(view! {FieldLabel(node_ref = title) {{move || i18n::text(label)}}});
    let title = match help {
        Some(help) => AnyView::new(view! {
            box(class = "gds-settings-label-trigger") {
                HintTooltip(text = Signal::derive_local(move || i18n::text(help))) {{title}}
            }
        }),
        None => title,
    };
    AnyView::new(view! {
        SettingRow {
            SettingLabel {
                {title}
                {help.map(|key| view! {SettingDescription {{move || i18n::text(key)}}}.into_view())}
                {move || error.and_then(|err| err.get()).map(|msg| view! {
                    text(class = "gds-setting-error") {{msg}}
                }.into_view())}
            }
            SettingActions {
                {reset}
                SettingControl {{control}}
            }
        }
    })
}

pub fn toggle_with_reset(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<bool>,
    default: bool,
    focus: NodeRef,
    reset: impl Fn() + Clone + 'static,
) -> AnyView {
    toggle_with_reset_disabled(
        label,
        help,
        value,
        default,
        Signal::stored_local(false),
        focus,
        reset,
    )
}

fn toggle_with_reset_disabled(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<bool>,
    default: bool,
    disabled: Signal<bool, LocalStorage>,
    focus: NodeRef,
    reset: impl Fn() + Clone + 'static,
) -> AnyView {
    let title = NodeRef::new();
    let modified = Signal::derive_local(move || value.get().is_some_and(|v| v != default));
    let control = AnyView::new(view! {
        ToggleSwitch(checked = value, disabled = disabled, labelled_by = Some(title))
    });
    field_row(
        label,
        help,
        None,
        title,
        reset_button_disabled(modified, disabled, focus, None, reset),
        control,
    )
}

pub fn toggle_setting(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<bool>,
    default: bool,
    focus: NodeRef,
) -> AnyView {
    toggle_setting_disabled(
        label,
        help,
        value,
        default,
        Signal::stored_local(false),
        focus,
    )
}

pub fn toggle_setting_disabled(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<bool>,
    default: bool,
    disabled: Signal<bool, LocalStorage>,
    focus: NodeRef,
) -> AnyView {
    toggle_with_reset_disabled(label, help, value, default, disabled, focus, move || {
        value.write(default)
    })
}

pub fn number_setting(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<f64>,
    range: NumberRange,
    unit: &'static str,
    default: f64,
    focus: NodeRef,
) -> AnyView {
    number_setting_disabled(
        label,
        help,
        value,
        range,
        unit,
        default,
        Signal::stored_local(false),
        focus,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn number_setting_disabled(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<f64>,
    range: NumberRange,
    unit: &'static str,
    default: f64,
    disabled: Signal<bool, LocalStorage>,
    focus: NodeRef,
) -> AnyView {
    let title = NodeRef::new();
    let modified = Signal::derive_local(move || {
        value
            .get()
            .is_some_and(|v| !range.equivalent(v as f32, default as f32))
    });
    let reset = reset_button_disabled(modified, disabled, focus, None, move || {
        value.write(default)
    });
    let control = AnyView::new(view! {
        row(class = "gds-setting-number-row") {
            NumberControl(
                value = value,
                range = range,
                disabled = disabled,
                label = i18n::text_untracked(label),
                labelled_by = Some(title),
            )
            text(class = "gds-setting-number-value") {
                {move || format!("{:.0}{unit}", value.get().unwrap_or(default))}
            }
        }
    });
    field_row(label, help, None, title, reset, control)
}

pub fn select_setting(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<String>,
    default: &'static str,
    options: &'static [(&'static str, &'static str)],
    focus: NodeRef,
) -> AnyView {
    let title = NodeRef::new();
    let modified = Signal::derive_local(move || value.get().is_some_and(|v| v != default));
    let reset = reset_button(modified, focus, None, move || {
        value.write(default.to_owned())
    });
    let control = AnyView::new(view! {
        Select(value = value) {
            SelectTrigger(labelled_by = Some(title)) {
                SelectValue()
            }
            SelectContent {
                {options
                    .iter()
                    .map(|&(key, label_key)| {
                        let text = i18n::text_untracked(label_key);
                        AnyView::new(view! {
                            SelectItem(value = key.to_owned(), text = text) {
                                {move || i18n::text(label_key)}
                            }
                        })
                    })
                    .collect::<Vec<_>>()}
            }
        }
    });
    field_row(label, help, None, title, reset, control)
}

pub fn language_setting(
    label: &'static str,
    value: Binding<Option<Language>>,
    focus: NodeRef,
) -> AnyView {
    let title = NodeRef::new();
    let modified = Signal::derive_local(move || value.get().flatten().is_some());
    let reset = reset_button(modified, focus, None, move || value.write(None));
    let encoded = Binding::controlled(
        Signal::derive_local(move || match value.get().flatten() {
            None => String::new(),
            Some(Language::Chinese) => "zh-CN".to_owned(),
            Some(Language::English) => "en-US".to_owned(),
        }),
        move |chosen: String| match chosen.as_str() {
            "" => value.write(None),
            "zh-CN" => value.write(Some(Language::Chinese)),
            "en-US" => value.write(Some(Language::English)),
            _ => {}
        },
    );
    let options = Signal::derive_local(|| {
        vec![
            SearchOption::new("", i18n::text("form-default")).with_keywords([
                "system",
                "default",
                "automatic",
                "系统",
                "默认",
                "自动",
            ]),
            SearchOption::new("zh-CN", "简体中文")
                .with_keywords(["zh", "zh-CN", "Chinese", "中文", "简体"]),
            SearchOption::new("en-US", "English").with_keywords(["en", "en-US", "英语", "英文"]),
        ]
    });
    let control = AnyView::new(view! {
        SearchChoiceField(
            value = encoded,
            options = options,
            labelled_by = Some(title),
        )
    });
    field_row(label, None, None, title, reset, control)
}

pub fn font_setting(
    label: &'static str,
    value: Binding<Option<String>>,
    default: Option<String>,
    allow_system_default: bool,
    focus: NodeRef,
) -> AnyView {
    let title = NodeRef::new();
    let default_for_mod = default.clone();
    let modified = Signal::derive_local(move || {
        value
            .get()
            .is_some_and(|current| current != default_for_mod)
    });
    let default_for_reset = default.clone();
    let reset = reset_button(modified, focus, None, move || {
        value.write(default_for_reset.clone())
    });

    let families: RwSignal<Option<Vec<String>>, LocalStorage> = RwSignal::new_local(None);
    if let Some(app) = Gds::try_current() {
        let fonts = app.fonts();
        let scope = app.tasks().owner_scope("Settings fonts");
        let job = scope.spawn_blocking_named("List system fonts", move || {
            fonts.scope(crate::appearance::typography::installed_families)
        });
        let task = app.tasks().deliver_ui(job, move |result| {
            if let Ok(names) = result {
                families.set(Some(names));
            }
        });
        on_cleanup_local(move || drop(task));
    }

    let options = Signal::derive_local(move || {
        let mut items: Vec<SearchOption> = Vec::new();
        if allow_system_default {
            items.push(
                SearchOption::new("", i18n::text("form-default")).with_keywords([
                    "system",
                    "default",
                    "automatic",
                    "系统",
                    "默认",
                    "自动",
                ]),
            );
        }
        let loaded = families.with(|names| {
            if let Some(list) = names {
                items.extend(
                    list.iter()
                        .map(|name| SearchOption::new(name.clone(), name.clone())),
                );
                true
            } else {
                false
            }
        });
        if let Some(current) = value.get().flatten()
            && !current.is_empty()
            && !items.iter().any(|item| item.value == current)
        {
            let display = if loaded {
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("family", current.clone());
                Gds::try_current()
                    .map(|gds| gds.i18n().format("form-font-missing", Some(&args)))
                    .unwrap_or_else(|| current.clone())
            } else {
                current.clone()
            };
            items.push(SearchOption::new(current, display));
        }
        items
    });

    let encoded = Binding::controlled(
        Signal::derive_local(move || value.get().flatten().unwrap_or_default()),
        move |chosen: String| {
            if chosen.is_empty() {
                if allow_system_default {
                    value.write(None);
                }
            } else {
                value.write(Some(chosen));
            }
        },
    );
    let control = AnyView::new(view! {
        SearchChoiceField(
            value = encoded,
            options = options,
            labelled_by = Some(title),
        )
    });
    field_row(label, None, None, title, reset, control)
}

fn text_setting(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<String>,
    default: &'static str,
    error: Option<Signal<Option<String>, LocalStorage>>,
    focus: NodeRef,
) -> AnyView {
    let title = NodeRef::new();
    let modified = Signal::derive_local(move || value.get().is_some_and(|v| v != default));
    let reset = reset_button(modified, focus, None, move || {
        value.write(default.to_owned())
    });
    let invalid = match error {
        Some(err) => Signal::derive_local(move || err.get().is_some()),
        None => Signal::stored_local(false),
    };
    let control = AnyView::new(view! {
        InputField(
            value = value,
            compact = true,
            invalid = invalid,
            labelled_by = Some(title),
        )
    });
    field_row(label, help, error, title, reset, control)
}

pub fn optional_path_setting(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<Option<PathBuf>>,
    error: Option<Signal<Option<String>, LocalStorage>>,
    focus: NodeRef,
) -> AnyView {
    let text = Binding::controlled(
        Signal::derive_local(move || {
            value
                .get()
                .flatten()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        }),
        move |next: String| {
            if next.is_empty() {
                value.write(None);
            } else {
                value.write(Some(PathBuf::from(next)));
            }
        },
    );
    text_setting(label, help, text, "", error, focus)
}

pub fn string_list_setting(
    label: &'static str,
    help: Option<&'static str>,
    value: Binding<Vec<String>>,
    focus: NodeRef,
) -> AnyView {
    let title = NodeRef::new();
    let modified = Signal::derive_local(move || value.get().is_some_and(|items| !items.is_empty()));
    let reset = reset_button(modified, focus, None, move || value.write(Vec::new()));
    let text = Binding::controlled(
        Signal::derive_local(move || value.get().unwrap_or_default().join("\n")),
        move |next: String| {
            let items = next
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
            value.write(items);
        },
    );
    let control = AnyView::new(view! {
        TextareaField(value = text, labelled_by = Some(title))
    });
    field_row(label, help, None, title, reset, control)
}
