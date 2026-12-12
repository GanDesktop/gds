use zgui::prelude::*;
use zgui::reactive::LocalStorage;
use zgui::{component, include_css, view};
use zgui_ui::{TooltipContentProps, TooltipProps, TooltipTriggerProps};

use super::{Shortcut, ShortcutBadgeProps};
use crate::appearance::tokens::TOOLTIP_DELAY;
use crate::ui::tooltip::{
    TooltipTextProps, TooltipTransientGuardProps, install_tooltip_stylesheet,
};

pub(crate) const SHEET: &str = include_css!("hint.css");

fn install_shortcut_hint_stylesheet() {
    if zgui::view::current_host().is_some() {
        install_tooltip_stylesheet();
        zgui::view::install_stylesheet("gds-ui-shortcut-hint", SHEET);
    }
}

pub(crate) fn wrap_shortcut_tooltip(
    trigger: AnyView,
    label: Option<Signal<String, LocalStorage>>,
    shortcut: Signal<Option<Shortcut>, LocalStorage>,
) -> AnyView {
    install_shortcut_hint_stylesheet();
    AnyView::new(view! {
        Tooltip(delay = TOOLTIP_DELAY) {
            TooltipTransientGuard()
            TooltipTrigger {{trigger}}
            TooltipContent(class = "gds-tooltip-content", arrow = false) {
                row(class = "gds-shortcut-hint") {
                    {label.map(|text| {
                        view! {
                            box(class = "gds-shortcut-hint__label") {
                                TooltipText(text = text)
                            }
                        }
                        .into_view()
                    })}
                    {move || {
                        shortcut.get().map(|key| {
                            view! {
                                box(class = "gds-shortcut-hint__keys") {
                                    ShortcutBadge(shortcut = key)
                                }
                            }
                            .into_view()
                        })
                    }}
                }
            }
        }
    })
}

/// Tooltip wrapper displaying an action label on the left (`14px`, `--gds-panel-foreground`)
/// paired with its `22px` [`ShortcutBadge`] on the right (`gap: 16px`).
#[component]
pub fn ShortcutHint(
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(optional)] shortcut: Option<Shortcut>,
    #[prop(into, default = Signal::stored_local(true))] shortcut_enabled: Signal<
        bool,
        LocalStorage,
    >,
    children: Children,
) -> impl IntoView {
    let active_shortcut =
        Signal::derive_local(move || shortcut_enabled.get().then(|| shortcut.clone()).flatten());
    wrap_shortcut_tooltip(children.into_view_once(), Some(label), active_shortcut)
}
