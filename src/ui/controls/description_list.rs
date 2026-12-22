//! Structured key-value inspector list modeled after GPUI Kit `DescriptionList`.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};

const DESC_SHEET: &str = "gds-ui-description-list";
const DESC_CSS: &str = include_css!("description_list.css");

fn install_desc_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(DESC_SHEET, DESC_CSS);
    }
}

/// Orientation of label/value pairs inside a [`DescriptionList`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DescriptionLayout {
    #[default]
    Horizontal,
    Vertical,
}

impl DescriptionLayout {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// Text density tier for [`DescriptionList`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DescriptionSize {
    Sm,
    #[default]
    Md,
}

impl DescriptionSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }
}

/// Alignment of values inside a horizontal [`DescriptionList`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DescriptionValueAlign {
    #[default]
    Start,
    End,
}

impl DescriptionValueAlign {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

/// Key-value metadata list for desktop inspector panes and detail cards.
#[component]
pub fn DescriptionList(
    #[prop(default = DescriptionLayout::Horizontal)] layout: DescriptionLayout,
    #[prop(default = DescriptionSize::Md)] size: DescriptionSize,
    #[prop(default = DescriptionValueAlign::Start)] align: DescriptionValueAlign,
    #[prop(default = false)] bordered: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_desc_stylesheet();
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-layout"),
            Some(layout.as_str().to_owned()),
        )
        .attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()))
        .attribute(AttrName::new("data-align"), Some(align.as_str().to_owned()))
        .attribute(
            AttrName::new("data-bordered"),
            bordered.then(|| "true".to_owned()),
        );

    view! {
        column(class = "gds-desc-list", {..own}, class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Single key-value entry inside a [`DescriptionList`].
#[component]
pub fn DescriptionRow(
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(optional)] icon: Option<IconName>,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_desc_stylesheet();
    view! {
        box(class = "gds-desc-row", class = class, {..attrs}) {
            row(class = "gds-desc-row__label") {
                {icon.map(|name| AnyView::new(view! { Icon(name = name, size = 14.0) }))}
                text(a11y:role = zgui::vocab::Role::Label, a11y:label = move || label.get()) {{move || label.get()}}
            }
            row(class = "gds-desc-row__body") {
                row(class = "gds-desc-row__value") {
                    {children.into_view_once()}
                }
                {trailing.map(|action| {
                    AnyView::new(view! {
                        box(class = "gds-desc-row__trailing") { {action} }
                    })
                })}
            }
        }
    }
}
