//! Scoped translucent loading overlay locking a local region while async work completes.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};

use crate::ui::primitives::spinner::SpinnerProps;

const LOADING_OVERLAY_SHEET: &str = "gds-ui-loading-overlay";
const LOADING_OVERLAY_CSS: &str = include_css!("loading_overlay.css");

fn install_loading_overlay_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(LOADING_OVERLAY_SHEET, LOADING_OVERLAY_CSS);
    }
}

/// Relative container that overlays a translucent scrim and [`crate::ui::Spinner`] over `children`
/// while `visible` is `true`, blocking pointer interaction and marking the region `busy`.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn LoadingOverlay(
    #[prop(into)] visible: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(default = 24.0)] spinner_size: f32,
    #[prop(default = true)] blur: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_loading_overlay_stylesheet();
    let host_attrs = Attrs::new()
        .attribute(AttrName::new("data-busy"), move || {
            visible.get().then(|| "true".to_owned())
        })
        .a11y_from(A11yBinding::unspecified().busy(move || visible.get()));

    view! {
        box(class = "gds-loading-overlay-host", {..host_attrs}, class = class, {..attrs}) {
            {children.into_view_once()}
            {move || {
                visible.get().then(|| {
                    let text_slot = label.map(|sig| {
                        AnyView::new(view! {
                            text(class = "gds-loading-overlay__label") {{move || sig.get()}}
                        })
                    });
                    AnyView::new(view! {
                        column(
                            class = "gds-loading-overlay__scrim",
                            attr:data-blur = blur.then(|| "true".to_owned()),
                            a11y:role = Role::Status,
                            a11y:busy = true,
                            on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                                ev.prevent_default();
                                ev.stop_propagation();
                            },
                            on:click = |ev: &mut EventCx<'_, events::Click>| {
                                ev.stop_propagation();
                            },
                        ) {
                            box(a11y:hidden = true) {
                                Spinner(size = spinner_size)
                            }
                            {text_slot}
                        }
                    })
                })
            }}
        }
    }
}
