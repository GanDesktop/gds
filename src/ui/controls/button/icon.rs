use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::Either;
use zgui::{component, view};
use zgui_ui::{ButtonProps as ZuiButtonProps, ButtonSize, ButtonVariant};

use crate::ui::Shortcut;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::keytips::anchor_when;
use crate::ui::spinner::SpinnerProps;

const fn icon_px_for_size(size: ButtonSize) -> f32 {
    match size {
        ButtonSize::IconXs | ButtonSize::Xs => 12.0,
        ButtonSize::IconSm | ButtonSize::Sm => 14.0,
        ButtonSize::IconLg | ButtonSize::Lg => 18.0,
        ButtonSize::Icon | ButtonSize::Md => crate::appearance::tokens::ICON_SIZE,
    }
}

/// Shared `32x32px` icon-only control wrapping `zgui_ui::Button` with accessible name, loading
/// spinner, `Corner` hold-to-reveal keytip, and `ShortcutHint` tooltip.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn IconButton(
    #[prop(into)] icon: Signal<IconName, LocalStorage>,
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(default = ButtonVariant::Ghost)] variant: ButtonVariant,
    #[prop(default = ButtonSize::Icon)] size: ButtonSize,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] loading: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] active: Signal<bool, LocalStorage>,
    #[prop(into, optional)] toggled: Option<Signal<bool, LocalStorage>>,
    #[prop(optional)] shortcut: Option<Shortcut>,
    #[prop(into, default = Signal::stored_local(true))] shortcut_enabled: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(default = true)] tooltip: bool,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    super::install_button_stylesheets();
    let resolved_ref = node_ref.unwrap_or_default();
    let effective_disabled = Signal::derive_local(move || disabled.get() || loading.get());
    let can_advertise =
        Signal::derive_local(move || shortcut_enabled.get() && !effective_disabled.get());

    if let Some(ref key) = shortcut {
        anchor_when(resolved_ref, key.clone(), can_advertise);
    }

    let own = super::button_attrs(
        Attrs::new().a11y_from(A11yBinding::unspecified().label(move || label.get())),
        toggled,
        loading,
        active,
        shortcut.as_ref(),
        can_advertise,
    );
    let glyph_size = icon_px_for_size(size);

    let core = AnyView::new(view! {
        ZuiButton(
            variant = variant,
            size = size,
            disabled = effective_disabled,
            node_ref = Some(resolved_ref),
            class = "gds-icon-button",
            class = class,
            {..own},
            {..attrs}
        ) {
            {move || {
                if loading.get() {
                    Either::Left(view! { Spinner(size = glyph_size) }.into_view())
                } else {
                    Either::Right(
                        view! {
                            Icon(name = icon, size = glyph_size)
                        }
                        .into_view(),
                    )
                }
            }}
        }
    });

    if tooltip {
        super::wrap_tooltip(core, Some(label), shortcut, can_advertise)
    } else {
        core
    }
}
