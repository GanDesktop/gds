//! Settings rows shared by the reading and appearance categories.
use super::text;
use gds::ui::{
    IconButtonProps, IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::{FieldLabelProps, InputFieldProps},
    settings::{SettingActionsProps, SettingControlProps, SettingLabelProps, SettingRowProps},
};
use zgui::prelude::*;
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

fn row(label: &'static str, control: AnyView) -> AnyView {
    AnyView::new(view! {
        SettingRow {
            SettingLabel { FieldLabel {{text(label)}} }
            SettingActions { SettingControl {{control}} }
        }
    })
}

pub(super) fn choice<T: Copy + PartialEq + 'static, const N: usize>(
    label: &'static str,
    options: [(T, &'static str); N],
    read: impl Fn() -> T + 'static,
    write: impl Fn(T) + 'static,
) -> AnyView {
    let binding = Binding::controlled(
        Signal::derive_local(move || {
            let current = read();
            options
                .iter()
                .find(|(v, _)| *v == current)
                .map(|(_, key)| key.to_string())
                .unwrap_or_default()
        }),
        move |next: String| {
            if let Some((v, _)) = options.iter().find(|(_, key)| *key == next) {
                write(*v);
            }
        },
    );
    row(
        label,
        AnyView::new(view! {
            Select(value=binding) {
                SelectTrigger(label=text(label)) { SelectValue() }
                SelectContent {
                    {options.map(|(_, key)| {
                        let title = text(key);
                        AnyView::new(view! { SelectItem(value=key, text=title.clone()) {{title}} })
                    }).into_iter().collect::<Vec<_>>()}
                }
            }
        }),
    )
}

pub(super) fn adjust(
    label: &'static str,
    read: impl Fn() -> u16 + 'static,
    range: std::ops::RangeInclusive<u16>,
    step: u16,
    unit: &'static str,
    write: impl Fn(u16) + Copy + 'static,
) -> AnyView {
    let (low, high) = range.into_inner();
    let value = Signal::derive_local(read);
    let title = text(label);
    let less = format!("{} · {title}", text("mail-work-less"));
    let more = format!("{} · {title}", text("mail-work-more"));
    row(
        label,
        AnyView::new(view! {
            row(class="mail-settings-stepper") {
                IconButton(icon=IconName::Minus, label=less, disabled=Signal::derive_local(move || value.get() <= low),
                    on:click=move |_| write(value.get_untracked().saturating_sub(step).max(low)))
                text(class="mail-settings-value") {{move || format!("{}{unit}", value.get())}}
                IconButton(icon=IconName::Plus, label=more, disabled=Signal::derive_local(move || value.get() >= high),
                    on:click=move |_| write(value.get_untracked().saturating_add(step).min(high)))
            }
        }),
    )
}

pub(super) fn entry(
    label: &'static str,
    placeholder: Option<&'static str>,
    value: RwSignal<String, LocalStorage>,
    apply: impl Fn() + Copy + 'static,
) -> AnyView {
    let binding = Binding::controlled(Signal::derive_local(move || value.get()), move |v| {
        value.set(v)
    });
    row(
        label,
        AnyView::new(view! {
            row(class="mail-settings-entry") {
                InputField(class="mail-settings-input", label=text(label), placeholder=placeholder.map(text).unwrap_or_default(),
                    compact=true, value=binding, on:key_down=move |event| {
                        if !event.repeat && event.key == zgui::vocab::Key::Named(zgui::vocab::NamedKey::Enter) {
                            event.prevent_default(); event.stop_propagation(); apply();
                        }
                    })
                Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline, on:click=move |_| apply()) {{text("mail-work-apply")}}
            }
        }),
    )
}
