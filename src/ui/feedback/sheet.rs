//! Slide-over edge drawer (`Sheet`) modeled after GPUI Kit `Sheet` over `zgui_ui::Sheet`.

pub use zgui_ui::SheetSide;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, StoredValue};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};
use zgui_ui::overlay::OverlayState;
use zgui_ui::{
    OverlayStyle, SheetContentProps as ZuiSheetContentProps,
    SheetDescriptionProps as ZuiSheetDescriptionProps, SheetFooterProps as ZuiSheetFooterProps,
    SheetHeaderProps as ZuiSheetHeaderProps, SheetProps as ZuiSheetProps, SheetStyle,
    SheetTitleProps as ZuiSheetTitleProps,
};
use zgui_ui_primitives::Binding;

use crate::app::ui::register_transient_overlay;
use crate::ui::button::{ButtonSize, IconButtonProps};
use crate::ui::icon::IconName;
use crate::ui::support::i18n_text_or;

const ZUI_OVERLAY_SHEET: &str = "zui-overlay";
const ZUI_SHEET_SHEET: &str = "zui-sheet";
const SHEET_NAME: &str = "gds-ui-sheet";
const SHEET_CSS: &str = include_css!("sheet.css");

fn install_sheet_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_OVERLAY_SHEET, OverlayStyle::CSS);
        zgui::view::install_stylesheet(ZUI_SHEET_SHEET, SheetStyle::CSS);
        zgui::view::install_stylesheet(SHEET_NAME, SHEET_CSS);
    }
}

/// Width/height size tier for [`Sheet`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SheetSize {
    Sm,
    #[default]
    Md,
    Lg,
}

impl SheetSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
            Self::Lg => "lg",
        }
    }
}

#[component]
fn SheetOverlayRegistrar() -> impl IntoView {
    if let Some(overlay) = OverlayState::current() {
        register_transient_overlay(overlay);
    }
}

/// Edge-anchored slide-over drawer with focus trap, scrim dismissal, Escape handling, and header/footer slots.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Sheet(
    #[prop(into)] open: Binding<bool>,
    #[prop(default = SheetSide::Right)] side: SheetSide,
    #[prop(default = SheetSize::Md)] size: SheetSize,
    #[prop(into, optional)] title: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(default = true)] show_close: bool,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_outside_press: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_escape: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] footer: Option<ChildrenFn>,
    children: ChildrenFn,
) -> impl IntoView {
    install_sheet_stylesheet();
    let children = StoredValue::new_local(children);
    let footer = StoredValue::new_local(footer);
    let attrs = StoredValue::new_local(attrs);
    let class = StoredValue::new_local(class);
    let has_header = title.is_some() || description.is_some() || show_close;
    let close_label = Signal::derive_local(|| i18n_text_or("sheet-close", "Close panel"));

    view! {
        ZuiSheet(open = open) {
            SheetOverlayRegistrar()
            ZuiSheetContent(
                side = side,
                dismiss_on_outside_press = dismiss_on_outside_press,
                dismiss_on_escape = dismiss_on_escape,
                dismiss_control = false,
                class = "gds-sheet",
                class = class.get_value(),
                {..Attrs::new().attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()))},
                {..attrs.get_value()}
            ) {
                {has_header.then(|| {
                    AnyView::new(view! {
                        ZuiSheetHeader(class = "gds-sheet__header") {
                            row(class = "gds-sheet__head-row") {
                                column(class = "gds-sheet__head-text") {
                                    {title.map(|sig| AnyView::new(view! {
                                        ZuiSheetTitle(class = "gds-sheet__title") {{move || sig.get()}}
                                    }))}
                                    {description.map(|sig| AnyView::new(view! {
                                        ZuiSheetDescription(class = "gds-sheet__description") {{move || sig.get()}}
                                    }))}
                                }
                                {show_close.then(|| AnyView::new(view! {
                                    IconButton(
                                        icon = IconName::X,
                                        size = ButtonSize::IconXs,
                                        label = close_label,
                                        on:click = move |_| open.write(false),
                                    )
                                }))}
                            }
                        }
                    })
                })}
                scroll(class = "gds-sheet__body-scroll") {
                    column(class = "gds-sheet__body") {
                        {children.with_value(|c| c.view())}
                    }
                }
                {footer.with_value(|f| {
                    f.as_ref().map(|render| {
                        let foot_view = render.view();
                        AnyView::new(view! {
                            ZuiSheetFooter(class = "gds-sheet__footer") { {foot_view} }
                        })
                    })
                })}
            }
        }
    }
}
