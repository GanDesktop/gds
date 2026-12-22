//! Deliberate non-outside-dismissible `AlertDialog` over `zgui_ui::AlertDialog`.

pub use zgui_ui::AlertDialogSize;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, StoredValue, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};
use zgui_ui::overlay::OverlayState;
use zgui_ui::{
    AlertDialogContentProps as ZuiAlertDialogContentProps,
    AlertDialogDescriptionProps as ZuiAlertDialogDescriptionProps,
    AlertDialogFooterProps as ZuiAlertDialogFooterProps,
    AlertDialogHeaderProps as ZuiAlertDialogHeaderProps, AlertDialogProps as ZuiAlertDialogProps,
    AlertDialogStyle, AlertDialogTitleProps as ZuiAlertDialogTitleProps, DialogStyle, OverlayStyle,
};
use zgui_ui_primitives::Binding;

use crate::app::ui::register_transient_overlay;
use crate::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

const ZUI_OVERLAY_SHEET: &str = "zui-overlay";
const ZUI_DIALOG_SHEET: &str = "zui-dialog";
const ZUI_ALERT_SHEET: &str = "zui-alert-dialog";
const ALERT_SHEET: &str = "gds-ui-alert-dialog";
const ALERT_CSS: &str = include_css!("alert_dialog.css");

fn install_alert_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_OVERLAY_SHEET, OverlayStyle::CSS);
        zgui::view::install_stylesheet(ZUI_DIALOG_SHEET, DialogStyle::CSS);
        zgui::view::install_stylesheet(ZUI_ALERT_SHEET, AlertDialogStyle::CSS);
        zgui::view::install_stylesheet(ALERT_SHEET, ALERT_CSS);
    }
}

/// Severity tone for [`AlertDialog`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlertTone {
    #[default]
    Warning,
    Destructive,
    Info,
}

impl AlertTone {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Destructive => "destructive",
            Self::Info => "info",
        }
    }

    #[must_use]
    pub const fn default_icon(self) -> IconName {
        match self {
            Self::Warning => IconName::TriangleAlert,
            Self::Destructive => IconName::CircleAlert,
            Self::Info => IconName::Info,
        }
    }
}

#[component]
fn AlertOverlayRegistrar() -> impl IntoView {
    if let Some(overlay) = OverlayState::current() {
        register_transient_overlay(overlay);
    }
}

/// High-attention modal alert requiring an explicit Cancel/Confirm decision (scrim presses never dismiss).
#[allow(clippy::too_many_arguments)]
#[component]
pub fn AlertDialog(
    #[prop(into)] open: Binding<bool>,
    #[prop(into)] title: Signal<String, LocalStorage>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(default = AlertTone::Warning)] tone: AlertTone,
    #[prop(default = AlertDialogSize::Default)] size: AlertDialogSize,
    #[prop(into, optional)] confirm_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] cancel_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(true))] dismiss_on_escape: Signal<
        bool,
        LocalStorage,
    >,
    #[prop(optional)] on_confirm: Option<UnsyncCallback<()>>,
    #[prop(optional)] on_cancel: Option<UnsyncCallback<()>>,
    #[prop(optional)] children: Option<ChildrenFn>,
) -> impl IntoView {
    install_alert_stylesheet();
    let children = StoredValue::new_local(children);
    let confirm_lbl = confirm_label
        .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("alert-confirm", "Confirm")));
    let cancel_lbl = cancel_label
        .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("alert-cancel", "Cancel")));
    let confirm_variant = match tone {
        AlertTone::Destructive => ButtonVariant::Destructive,
        AlertTone::Warning | AlertTone::Info => ButtonVariant::Default,
    };

    view! {
        ZuiAlertDialog(open = open) {
            AlertOverlayRegistrar()
            ZuiAlertDialogContent(
                size = size,
                dismiss_on_escape = dismiss_on_escape,
                class = "gds-alert-dialog",
                {..Attrs::new().attribute(AttrName::new("data-tone"), Some(tone.as_str().to_owned()))}
            ) {
                ZuiAlertDialogHeader(class = "gds-alert-dialog__header") {
                    row(class = "gds-alert-dialog__head-row") {
                        box(class = "gds-alert-dialog__icon", a11y:hidden = true) {
                            Icon(name = tone.default_icon(), size = 18.0)
                        }
                        column(class = "gds-alert-dialog__head-text") {
                            ZuiAlertDialogTitle(class = "gds-alert-dialog__title") {
                                {move || title.get()}
                            }
                            {description.map(|sig| AnyView::new(view! {
                                ZuiAlertDialogDescription(class = "gds-alert-dialog__desc") {
                                    {move || sig.get()}
                                }
                            }))}
                        }
                    }
                }
                {children.with_value(|opt| opt.as_ref().map(|c| AnyView::new(view! {
                    box(class = "gds-alert-dialog__body") { {c.view()} }
                })))}
                ZuiAlertDialogFooter(class = "gds-alert-dialog__footer") {
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        on:click = move |_| {
                            open.write(false);
                            if let Some(cb) = on_cancel {
                                cb.run(());
                            }
                        },
                    ) { {move || cancel_lbl.get()} }
                    Button(
                        variant = confirm_variant,
                        size = ButtonSize::Sm,
                        on:click = move |_| {
                            open.write(false);
                            if let Some(cb) = on_confirm {
                                cb.run(());
                            }
                        },
                    ) { {move || confirm_lbl.get()} }
                }
            }
        }
    }
}
