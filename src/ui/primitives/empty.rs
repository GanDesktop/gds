//! Centered empty-state surface modeled after GPUI Kit `Empty`.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};

const EMPTY_SHEET: &str = "gds-ui-empty";
const EMPTY_CSS: &str = include_css!("empty.css");

fn install_empty_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(EMPTY_SHEET, EMPTY_CSS);
    }
}

/// Centered empty state with optional icon media, title, description, and action slot.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn EmptyState(
    #[prop(optional)] icon: Option<IconName>,
    #[prop(default = 24.0)] icon_size: f32,
    #[prop(optional)] media: Option<AnyView>,
    #[prop(into, optional)] title: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(default = false)] compact: bool,
    #[prop(default = false)] bordered: bool,
    #[prop(optional)] action: Option<AnyView>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_empty_stylesheet();
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(
            AttrName::new("data-bordered"),
            bordered.then(|| "true".to_owned()),
        );

    let media_slot = if let Some(custom_media) = media {
        Some(AnyView::new(view! {
            box(class = "gds-empty-state__media") {
                {custom_media}
            }
        }))
    } else {
        icon.map(|name| {
            AnyView::new(view! {
                box(class = "gds-empty-state__media", a11y:hidden = true) {
                    Icon(name = name, size = icon_size)
                }
            })
        })
    };

    view! {
        column(class = "gds-empty-state", {..own}, class = class, {..attrs}) {
            {media_slot}
            {title.map(|sig| {
                AnyView::new(view! {
                    text(class = "gds-empty-state__title") {{move || sig.get()}}
                })
            })}
            {description.map(|sig| {
                AnyView::new(view! {
                    text(class = "gds-empty-state__description") {{move || sig.get()}}
                })
            })}
            {action.map(|view| {
                AnyView::new(view! {
                    row(class = "gds-empty-state__actions") { {view} }
                })
            })}
            {children.map(Children::into_view_once)}
        }
    }
}
