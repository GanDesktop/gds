//! Shared GDS buttons wrapping `zgui-ui::Button` with `36px` / `32x32px` sizing, `1px` `:focus-visible`
//! contours, `ShortcutHint` tooltips, and `140ms` inline / corner hold-to-reveal keytips.

mod icon;
mod menu;
#[cfg(test)]
mod tests;

pub use icon::{IconButton, IconButtonProps};
pub use menu::{ApplicationMenuButton, ApplicationMenuButtonProps};
pub use zgui_ui::{ButtonSize, ButtonVariant};

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, Either, current_host};
use zgui::vocab::Toggled;
use zgui::{component, include_css, view};
use zgui_ui::ButtonProps as ZuiButtonProps;

use crate::appearance::tokens::ICON_SIZE;
use crate::ui::Shortcut;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::keytips::KeytipSuffixProps;
use crate::ui::shortcut::wrap_shortcut_tooltip;
use crate::ui::spinner::SpinnerProps;

const SHEET: &str = include_css!("button.css");

pub(super) fn install_button_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-button", SHEET);
    }
}

pub(super) fn apply_toggled(attrs: Attrs, toggled: Option<Signal<bool, LocalStorage>>) -> Attrs {
    let Some(toggled) = toggled else {
        return attrs;
    };
    attrs
        .attribute(AttrName::new("data-toggled"), move || {
            toggled.get().then(|| "true".to_owned())
        })
        .a11y_from(A11yBinding::unspecified().toggled(move || {
            if toggled.get() {
                Toggled::True
            } else {
                Toggled::False
            }
        }))
}

pub(super) fn button_attrs(
    base: Attrs,
    toggled: Option<Signal<bool, LocalStorage>>,
    loading: Signal<bool, LocalStorage>,
    active: Signal<bool, LocalStorage>,
    shortcut: Option<&Shortcut>,
    shortcut_enabled: Signal<bool, LocalStorage>,
) -> Attrs {
    let mut attrs = apply_toggled(base, toggled)
        .attribute(AttrName::new("data-loading"), move || {
            loading.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-active"), move || {
            active.get().then(|| "true".to_owned())
        })
        .a11y_from(A11yBinding::unspecified().busy(move || loading.get()));
    if let Some(key) = shortcut {
        let hint = zgui::vocab::SharedString::from(key.display_tokens().join("+"));
        attrs = attrs.a11y_from(A11yBinding::unspecified().step(move |a11y| {
            if shortcut_enabled.get() {
                a11y.keyboard_shortcut(hint.clone())
            } else {
                a11y
            }
        }));
    }
    attrs
}

pub(super) fn wrap_tooltip(
    core: AnyView,
    label: Option<Signal<String, LocalStorage>>,
    shortcut: Option<Shortcut>,
    shortcut_enabled: Signal<bool, LocalStorage>,
) -> AnyView {
    if label.is_none() && shortcut.is_none() {
        return core;
    }
    let active_shortcut =
        Signal::derive_local(move || shortcut_enabled.get().then(|| shortcut.clone()).flatten());
    wrap_shortcut_tooltip(core, label, active_shortcut)
}

/// Standard `36px` GDS button wrapping `zgui_ui::Button` with optional leading icon, loading
/// spinner, `ShortcutHint` tooltip, and `140ms` width-animated inline keytip suffix.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Button(
    #[prop(default = ButtonVariant::Default)] variant: ButtonVariant,
    #[prop(default = ButtonSize::Md)] size: ButtonSize,
    #[prop(optional)] icon: Option<IconName>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] loading: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] active: Signal<bool, LocalStorage>,
    #[prop(into, optional)] toggled: Option<Signal<bool, LocalStorage>>,
    #[prop(into, optional)] tooltip: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] shortcut: Option<Shortcut>,
    #[prop(into, default = Signal::stored_local(true))] shortcut_enabled: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_button_stylesheets();
    let resolved_ref = node_ref.unwrap_or_default();
    let effective_disabled = Signal::derive_local(move || disabled.get() || loading.get());
    let can_advertise =
        Signal::derive_local(move || shortcut_enabled.get() && !effective_disabled.get());

    let own = button_attrs(
        Attrs::new(),
        toggled,
        loading,
        active,
        shortcut.as_ref(),
        can_advertise,
    );
    let inline_shortcut = shortcut.clone();

    let core = AnyView::new(view! {
        ZuiButton(
            variant = variant,
            size = size,
            disabled = effective_disabled,
            node_ref = Some(resolved_ref),
            class = "gds-button",
            class = class,
            {..own},
            {..attrs}
        ) {
            {move || {
                if loading.get() {
                    Either::Left(view! { Spinner(size = ICON_SIZE) }.into_view())
                } else {
                    Either::Right(
                        icon.map(|name| view! { Icon(name = name, size = ICON_SIZE) }.into_view()),
                    )
                }
            }}
            {children.into_view_once()}
            {inline_shortcut.map(|key| {
                view! {
                    KeytipSuffix(shortcut = key, enabled = can_advertise)
                }
                .into_view()
            })}
        }
    });

    if tooltip.is_some() {
        wrap_tooltip(core, tooltip, shortcut, can_advertise)
    } else {
        core
    }
}
