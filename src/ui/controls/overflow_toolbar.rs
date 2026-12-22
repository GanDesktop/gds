//! Responsive overflow toolbar that keeps leading actions inline and folds tail items into a `...` popover menu.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::view::current_host;
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, include_css, view};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::ui::button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::popover::AnchoredPopoverProps;
use crate::ui::support::i18n_text_or;

const OVERFLOW_SHEET: &str = "gds-ui-overflow-toolbar";
const OVERFLOW_CSS: &str = include_css!("overflow_toolbar.css");

fn install_overflow_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(OVERFLOW_SHEET, OVERFLOW_CSS);
    }
}

/// One action item displayed inline or folded into the overflow `...` menu of [`OverflowToolbar`].
#[derive(Clone)]
pub struct OverflowAction {
    pub id: String,
    pub label: String,
    pub icon: Option<IconName>,
    pub variant: ButtonVariant,
    pub disabled: bool,
    pub destructive: bool,
    pub on_click: UnsyncCallback<()>,
}

impl OverflowAction {
    /// Creates an enabled outline action for [`OverflowToolbar`].
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        on_click: UnsyncCallback<()>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            variant: ButtonVariant::Outline,
            disabled: false,
            destructive: false,
            on_click,
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        if destructive {
            self.variant = ButtonVariant::Destructive;
        }
        self
    }
}

/// Splits `total` actions into `(visible_count, overflow_count)` for a given `max_visible` budget.
#[must_use]
pub const fn partition_overflow(total: usize, max_visible: usize) -> (usize, usize) {
    if total <= max_visible {
        (total, 0)
    } else {
        (max_visible, total - max_visible)
    }
}

/// Horizontal action bar that keeps up to `max_visible` items inline and folds the rest into a `...` popover.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn OverflowToolbar(
    #[prop(into)] actions: Signal<Vec<OverflowAction>, LocalStorage>,
    #[prop(into, default = Signal::stored_local(4usize))] max_visible: Signal<usize, LocalStorage>,
    #[prop(default = ButtonSize::Sm)] size: ButtonSize,
    #[prop(into, optional)] more_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_overflow_stylesheet();
    let menu_open = RwSignal::new_local(false);
    let more_anchor = NodeRef::new();

    let open_bind = Binding::controlled(
        Signal::derive_local(move || menu_open.get()),
        move |next: bool| menu_open.set(next),
    );
    let resolved_more = more_label
        .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("overflow-more", "More actions")));
    let more_btn_size = match size {
        ButtonSize::Xs | ButtonSize::IconXs => ButtonSize::IconXs,
        ButtonSize::Sm | ButtonSize::IconSm => ButtonSize::IconSm,
        ButtonSize::Lg | ButtonSize::IconLg => ButtonSize::IconLg,
        ButtonSize::Md | ButtonSize::Icon => ButtonSize::Icon,
    };

    view! {
        row(class = "gds-overflow-toolbar", a11y:role = Role::Toolbar, class = class, {..attrs}) {
            {move || {
                let all = actions.get();
                let (vis_count, _) = partition_overflow(all.len(), max_visible.get());
                all.into_iter()
                    .take(vis_count)
                    .map(|act| {
                        let cb = act.on_click;
                        let dis = act.disabled;
                        let lbl = act.label;
                        match act.icon {
                            Some(ic) => AnyView::new(view! {
                                Button(
                                    variant = act.variant,
                                    size = size,
                                    icon = ic,
                                    disabled = Signal::stored_local(dis),
                                    on:click = move |_| cb.run(()),
                                ) { {lbl} }
                            }),
                            None => AnyView::new(view! {
                                Button(
                                    variant = act.variant,
                                    size = size,
                                    disabled = Signal::stored_local(dis),
                                    on:click = move |_| cb.run(()),
                                ) { {lbl} }
                            }),
                        }
                    })
                    .collect::<Vec<_>>()
            }}
            {move || {
                let all = actions.get();
                let (vis_count, overflow_count) = partition_overflow(all.len(), max_visible.get());
                if overflow_count == 0 {
                    return AnyView::new(());
                }
                let hidden: Vec<OverflowAction> = all.into_iter().skip(vis_count).collect();
                AnyView::new(view! {
                    box(class = "gds-overflow-toolbar__more") {
                        IconButton(
                            node_ref = more_anchor,
                            icon = IconName::Ellipsis,
                            variant = ButtonVariant::Outline,
                            size = more_btn_size,
                            class = if size == ButtonSize::Md { "gds-overflow-toolbar__more-btn--md" } else { "" },
                            label = resolved_more,
                            toggled = Signal::derive_local(move || menu_open.get()),
                            on:click = move |_| menu_open.update(|o| *o = !*o),
                        )
                        AnchoredPopover(
                            anchor = more_anchor,
                            open = open_bind,
                            placement = Signal::stored_local(Placement::new(Side::Bottom, Align::End)),
                            label = resolved_more,
                            class = "gds-overflow-toolbar__popover",
                        ) {
                            column(class = "gds-overflow-toolbar__list") {
                                {hidden
                                    .iter()
                                    .cloned()
                                    .map(|act| {
                                        let cb = act.on_click;
                                        let dis = act.disabled;
                                        let destructive =
                                            act.destructive || act.variant == ButtonVariant::Destructive;
                                        let lbl = act.label;
                                        let a11y_lbl = lbl.clone();
                                        let item_attrs = Attrs::new()
                                            .state(UiState::DISABLED, dis);
                                        AnyView::new(view! {
                                            control(
                                                class = "gds-overflow-toolbar__item",
                                                tabindex = if dis { Focus::Programmatic } else { Focus::Sequential },
                                                attr:data-disabled = dis.then(|| "true".to_owned()),
                                                attr:data-destructive = destructive.then(|| "true".to_owned()),
                                                a11y:role = Role::MenuItem,
                                                a11y:label = a11y_lbl,
                                                a11y:disabled = dis,
                                                {..item_attrs},
                                                on:click = move |_| {
                                                    if !dis {
                                                        menu_open.set(false);
                                                        cb.run(());
                                                    }
                                                },
                                                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                                    if !dis && matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                                                        ev.prevent_default();
                                                        ev.stop_propagation();
                                                        menu_open.set(false);
                                                        cb.run(());
                                                    }
                                                },
                                            ) {
                                                {act.icon.map(|ic| AnyView::new(view! {
                                                    Icon(name = ic, size = 14.0)
                                                }))}
                                                text(class = "gds-overflow-toolbar__item-label") { {lbl} }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()}
                            }
                        }
                    }
                })
            }}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::partition_overflow;

    #[test]
    fn partition_overflow_keeps_exact_fit_and_splits_excess() {
        assert_eq!(partition_overflow(0, 3), (0, 0));
        assert_eq!(partition_overflow(3, 3), (3, 0));
        assert_eq!(partition_overflow(5, 3), (3, 2));
        assert_eq!(partition_overflow(4, 0), (0, 4));
    }
}
