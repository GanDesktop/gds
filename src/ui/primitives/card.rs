//! Framed GDS `Card` and GPUI Kit-style titled `GroupBox` containers over `zgui_ui::Card`.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};
use zgui_ui::card::{CardActionProps as ZuiCardActionProps, CardHeaderProps as ZuiCardHeaderProps};
use zgui_ui::{
    CardContentProps as ZuiCardContentProps, CardDescriptionProps as ZuiCardDescriptionProps,
    CardFooterProps as ZuiCardFooterProps, CardProps as ZuiCardProps, CardStyle,
    CardTitleProps as ZuiCardTitleProps,
};

const ZUI_CARD_SHEET: &str = "zui-card";
const CARD_SHEET: &str = "gds-ui-card";
const CARD_CSS: &str = include_css!("card.css");

fn install_card_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_CARD_SHEET, CardStyle::CSS);
        zgui::view::install_stylesheet(CARD_SHEET, CARD_CSS);
    }
}

/// Elevated or calm-surface container card with hairline border and composable header/content/footer.
#[component]
pub fn Card(
    #[prop(default = false)] compact: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    let own = Attrs::new().attribute(
        AttrName::new("data-compact"),
        compact.then(|| "true".to_owned()),
    );
    view! {
        ZuiCard(class = "gds-card", {..own}, class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Top header block of a [`Card`].
#[component]
pub fn CardHeader(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    view! {
        ZuiCardHeader(class = "gds-card__header", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Title slot inside [`CardHeader`].
#[component]
pub fn CardTitle(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    view! {
        ZuiCardTitle(class = "gds-card__title", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Secondary description text inside [`CardHeader`].
#[component]
pub fn CardDescription(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    view! {
        ZuiCardDescription(class = "gds-card__description", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Trailing header action slot inside [`CardHeader`].
#[component]
pub fn CardAction(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    view! {
        ZuiCardAction(class = "gds-card__action", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Main body region inside a [`Card`].
#[component]
pub fn CardContent(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    view! {
        ZuiCardContent(class = "gds-card__content", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Bottom control row inside a [`Card`].
#[component]
pub fn CardFooter(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    view! {
        ZuiCardFooter(class = "gds-card__footer", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Calm titled section box modeled after GPUI Kit `GroupBox` for inspector panels and forms.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn GroupBox(
    #[prop(into, optional)] title: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] trailing: Option<AnyView>,
    #[prop(default = false)] outline: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_card_stylesheet();
    let own = Attrs::new().attribute(
        AttrName::new("data-outline"),
        outline.then(|| "true".to_owned()),
    );
    let has_head = title.is_some() || trailing.is_some();

    view! {
        column(
            class = "gds-group-box",
            a11y:role = Role::Group,
            {..own},
            class = class,
            {..attrs}
        ) {
            {has_head.then(|| {
                AnyView::new(view! {
                    row(class = "gds-group-box__head") {
                        {title.map(|sig| AnyView::new(view! {
                            text(class = "gds-group-box__title") {{move || sig.get()}}
                        }))}
                        {trailing.map(|trail| AnyView::new(view! {
                            box(class = "gds-group-box__trailing") { {trail} }
                        }))}
                    }
                })
            })}
            column(class = "gds-group-box__body") {
                {children.into_view_once()}
            }
        }
    }
}
