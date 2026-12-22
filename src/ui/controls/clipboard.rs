//! One-click clipboard copy button with temporary confirmation feedback, modeled after GPUI Kit `Clipboard`.

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zgui::platform::ClipboardKind;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback, on_cleanup_local};
use zgui::view::{AttrName, TimeoutHandle, Timers};
use zgui::{component, view};

use crate::ui::button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::primitives::tooltip::HintTooltipProps;
use crate::ui::support::i18n_text_or;

const DEFAULT_RESET_MS: u64 = 2000;

/// Button that copies text to the Wayland clipboard and briefly swaps its icon to `IconName::Check`.
///
/// Renders as an [`IconButton`](crate::ui::IconButton) when `label` is omitted, or as a labeled
/// [`Button`](crate::ui::button::Button) when `label` is provided.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn CopyButton(
    #[prop(into)] value: Signal<String, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] copied_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] tooltip: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] a11y_label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] variant: Option<ButtonVariant>,
    #[prop(optional)] size: Option<ButtonSize>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(default = DEFAULT_RESET_MS)] reset_ms: u64,
    #[prop(optional)] on_copied: Option<UnsyncCallback<String>>,
    #[prop(optional)] on_error: Option<UnsyncCallback<()>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    let copied = RwSignal::new_local(false);
    let timer_slot: Rc<RefCell<Option<TimeoutHandle>>> = Rc::new(RefCell::new(None));
    let cleanup_slot = Rc::clone(&timer_slot);
    on_cleanup_local(move || {
        if let Some(handle) = cleanup_slot.borrow_mut().take() {
            handle.cancel();
        }
    });

    let trigger_copy = move || {
        if disabled.get_untracked() {
            return;
        }
        let text = value.get_untracked();
        if let Some(clipboard) = try_use_clipboard() {
            clipboard.set_text(ClipboardKind::Standard, text.clone());
        } else if let Some(cb) = on_error {
            cb.run(());
            return;
        }
        copied.set(true);
        if let Some(prev) = timer_slot.borrow_mut().take() {
            prev.cancel();
        }
        if reset_ms > 0
            && let Some(timers) = Timers::current()
        {
            let handle = timers.set_timeout(Duration::from_millis(reset_ms), move || {
                let _ = copied.try_set(false);
            });
            *timer_slot.borrow_mut() = Some(handle);
        }
        if let Some(cb) = on_copied {
            cb.run(text);
        }
    };

    let icon = Signal::derive_local(move || {
        if copied.get() {
            IconName::Check
        } else {
            IconName::Copy
        }
    });

    let copied_attr = Attrs::new().attribute(AttrName::new("data-copied"), move || {
        copied.get().then(|| "true".to_owned())
    });

    if let Some(label_sig) = label {
        let resolved_variant = variant.unwrap_or(ButtonVariant::Outline);
        let resolved_size = size.unwrap_or(ButtonSize::Sm);
        let resolved_copied = copied_label
            .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("clipboard-copied", "Copied")));
        let icon_size = match resolved_size {
            ButtonSize::Xs | ButtonSize::IconXs => 12.0,
            ButtonSize::Sm | ButtonSize::IconSm => 14.0,
            ButtonSize::Lg | ButtonSize::IconLg => 18.0,
            ButtonSize::Md | ButtonSize::Icon => crate::appearance::tokens::ICON_SIZE,
        };
        return AnyView::new(view! {
            Button(
                variant = resolved_variant,
                size = resolved_size,
                disabled = disabled,
                tooltip = tooltip,
                class = class,
                {..copied_attr},
                {..attrs},
                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                    ev.stop_propagation();
                    trigger_copy();
                },
            ) {
                Icon(name = icon, size = icon_size)
                text {
                    {move || {
                        if copied.get() {
                            resolved_copied.get()
                        } else {
                            label_sig.get()
                        }
                    }}
                }
            }
        });
    }

    let resolved_variant = variant.unwrap_or(ButtonVariant::Ghost);
    let resolved_size = size.unwrap_or(ButtonSize::IconXs);
    let done_label = copied_label
        .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("clipboard-copied", "Copied")));

    if let (Some(tip_sig), Some(a11y_sig)) = (tooltip, a11y_label) {
        let tip = Signal::derive_local(move || {
            if copied.get() {
                done_label.get()
            } else {
                tip_sig.get()
            }
        });
        return AnyView::new(view! {
            HintTooltip(text = tip) {
                IconButton(
                    icon = icon,
                    variant = resolved_variant,
                    size = resolved_size,
                    label = a11y_sig,
                    tooltip = false,
                    disabled = disabled,
                    class = class,
                    {..copied_attr},
                    {..attrs},
                    on:click = move |ev: &mut EventCx<'_, events::Click>| {
                        ev.stop_propagation();
                        trigger_copy();
                    },
                )
            }
        });
    }

    let base_label = tooltip
        .or(a11y_label)
        .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("clipboard-copy", "Copy")));
    let accessible = Signal::derive_local(move || {
        if copied.get() {
            done_label.get()
        } else {
            base_label.get()
        }
    });

    AnyView::new(view! {
        IconButton(
            icon = icon,
            variant = resolved_variant,
            size = resolved_size,
            label = accessible,
            disabled = disabled,
            class = class,
            {..copied_attr},
            {..attrs},
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                trigger_copy();
            },
        )
    })
}
