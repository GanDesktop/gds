//! Hierarchical keyboard-navigable [`TreeView`] modeled after GPUI Kit `Tree`.

mod model;
#[cfg(test)]
mod tests;

pub use model::{
    TreeCheckState, TreeEntry, TreeItem, TreeKeyAction, compute_check_states, flatten_tree,
    resolve_tree_key, toggle_tree_check, visible_tree_window,
};

use std::collections::HashSet;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::vocab::{Key, NamedKey, PointerButton, Role};
use zgui::{component, include_css, view};
use zgui_ui_primitives::{Binding, Controllable};

use crate::ui::disclosure::DisclosureIconProps;
use crate::ui::icon::{IconName, IconProps};

const TREE_SHEET: &str = "gds-ui-tree";
const TREE_CSS: &str = include_css!("tree.css");
const INDENT_STEP_PX: f32 = 16.0;
const BASE_PAD_LEFT_PX: f32 = 6.0;

fn install_tree_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(TREE_SHEET, TREE_CSS);
    }
}

/// Keyboard-navigable hierarchical tree with animated disclosure chevrons, optional cascading tri-state checkboxes, and swatches/badges.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
#[component]
pub fn TreeView(
    #[prop(into)] items: Signal<Vec<TreeItem>, LocalStorage>,
    #[prop(into, optional)] selected: Binding<Option<String>>,
    #[prop(optional)] on_select: Option<UnsyncCallback<Option<String>>>,
    #[prop(into, optional)] expanded: Binding<HashSet<String>>,
    #[prop(optional)] default_expanded: Option<HashSet<String>>,
    #[prop(optional)] on_expanded_change: Option<UnsyncCallback<HashSet<String>>>,
    #[prop(default = false)] checkable: bool,
    #[prop(into, optional)] checked: Binding<HashSet<String>>,
    #[prop(optional)] default_checked: Option<HashSet<String>>,
    #[prop(optional)] on_checked_change: Option<UnsyncCallback<HashSet<String>>>,
    #[prop(optional)] on_activate: Option<UnsyncCallback<String>>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_tree_stylesheet();

    let chosen = Controllable::new(selected, None, on_select);
    let open_set = Controllable::new(
        expanded,
        default_expanded.unwrap_or_default(),
        on_expanded_change,
    );
    let checked_set = Controllable::new(
        checked,
        default_checked.unwrap_or_default(),
        on_checked_change,
    );
    let entries = Memo::new(move |_| {
        let roots = items.get();
        let exp = open_set.get();
        flatten_tree(&roots, &exp)
    });
    let check_states = Memo::new(move |_| {
        if !checkable {
            return std::collections::HashMap::new();
        }
        let roots = items.get();
        let cur = checked_set.get();
        compute_check_states(&roots, &cur)
    });

    let toggle_expand = move |id: String| {
        let mut next = open_set.get_untracked();
        if !next.remove(&id) {
            next.insert(id);
        }
        open_set.set(next);
    };

    let toggle_check = move |id: String| {
        let roots = items.get_untracked();
        let mut next = checked_set.get_untracked();
        toggle_tree_check(&roots, &mut next, &id);
        checked_set.set(next);
    };

    let mut tree_a11y = A11yBinding::new(Role::Tree);
    if let Some(label_sig) = label {
        tree_a11y = tree_a11y.label(move || label_sig.get());
    }

    view! {
        column(
            class = "gds-tree",
            tabindex = Focus::Sequential,
            {..Attrs::new().a11y_from(tree_a11y)},
            class = class,
            {..attrs},
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                let current_entries = entries.get_untracked();
                let cur_sel = chosen.get_untracked();
                let Some(action) = resolve_tree_key(&current_entries, cur_sel.as_deref(), &ev.key) else {
                    return;
                };
                ev.prevent_default();
                ev.stop_propagation();
                match action {
                    TreeKeyAction::Select(id) => chosen.set(Some(id)),
                    TreeKeyAction::Expand(id) => {
                        let mut next = open_set.get_untracked();
                        if next.insert(id) {
                            open_set.set(next);
                        }
                    }
                    TreeKeyAction::Collapse(id) => {
                        let mut next = open_set.get_untracked();
                        if next.remove(&id) {
                            open_set.set(next);
                        }
                    }
                    TreeKeyAction::Activate(id) => {
                        if checkable && matches!(ev.key, Key::Named(NamedKey::Space)) {
                            toggle_check(id);
                            return;
                        }
                        if let Some(entry) = current_entries.iter().find(|e| e.id == id)
                            && entry.is_folder
                        {
                            toggle_expand(id.clone());
                        }
                        if let Some(cb) = on_activate {
                            cb.run(id);
                        }
                    }
                }
            },
        ) {
            for entry in move || entries.get(), key = |e: &TreeEntry| {
                (
                    e.id.clone(),
                    e.depth,
                    e.is_folder,
                    e.disabled,
                    e.label.clone(),
                    e.badge.clone(),
                )
            } {
                {{
                    let entry_id = entry.id.clone();
                    let pad_left = BASE_PAD_LEFT_PX + entry.depth as f32 * INDENT_STEP_PX;
                    let is_folder = entry.is_folder;
                    let disabled = entry.disabled;
                    let label_text = entry.label.clone();

                    let id_sel = entry_id.clone();
                    let is_selected = Signal::derive_local(move || {
                        chosen.get().as_deref() == Some(id_sel.as_str())
                    });
                    let id_exp = entry_id.clone();
                    let is_expanded = Signal::derive_local(move || {
                        is_folder && open_set.get().contains(&id_exp)
                    });
                    let id_chk = entry_id.clone();
                    let check_state = Signal::derive_local(move || {
                        check_states
                            .get()
                            .get(&id_chk)
                            .copied()
                            .unwrap_or(TreeCheckState::Unchecked)
                    });

                    let mut row_a11y = A11yBinding::new(Role::TreeItem)
                        .label(label_text.clone())
                        .selected(move || is_selected.get())
                        .disabled(disabled);
                    if is_folder {
                        row_a11y = row_a11y.expanded(move || is_expanded.get());
                    }

                    let row_attrs = Attrs::new()
                        .attribute(AttrName::new("data-selected"), move || {
                            is_selected.get().then(|| "true".to_owned())
                        })
                        .attribute(
                            AttrName::new("data-disabled"),
                            disabled.then(|| "true".to_owned()),
                        )
                        .a11y_from(row_a11y);

                    let id_toggle = entry_id.clone();
                    let chevron = if is_folder {
                        AnyView::new(view! {
                            box(
                                class = "gds-tree__chevron-slot",
                                on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                    if ev.button == Some(PointerButton::Primary) {
                                        ev.stop_propagation();
                                    }
                                },
                                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                    ev.stop_propagation();
                                    if !disabled {
                                        toggle_expand(id_toggle.clone());
                                    }
                                },
                            ) {
                                DisclosureIcon(open = is_expanded, size = 14.0)
                            }
                        })
                    } else {
                        AnyView::new(view! { box(class = "gds-tree__chevron-slot", a11y:hidden = true) {} })
                    };

                    let id_check = entry_id.clone();
                    let checkbox_slot = checkable.then(|| {
                        let chk_label = label_text.clone();
                        let chk_attrs = Attrs::new().attribute(AttrName::new("data-state"), move || {
                            Some(check_state.get().as_str().to_owned())
                        });
                        AnyView::new(view! {
                            box(
                                class = "gds-tree__checkbox",
                                a11y:role = Role::CheckBox,
                                a11y:label = chk_label,
                                a11y:disabled = disabled,
                                {..chk_attrs},
                                on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                    if ev.button == Some(PointerButton::Primary) {
                                        ev.stop_propagation();
                                    }
                                },
                                on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                    ev.stop_propagation();
                                    if !disabled {
                                        toggle_check(id_check.clone());
                                    }
                                },
                            ) {
                                {move || match check_state.get() {
                                    TreeCheckState::Checked => Some(AnyView::new(view! {
                                        Icon(name = IconName::Check, size = 11.0)
                                    })),
                                    TreeCheckState::Indeterminate => Some(AnyView::new(view! {
                                        Icon(name = IconName::Minus, size = 11.0)
                                    })),
                                    TreeCheckState::Unchecked => None,
                                }}
                            }
                        })
                    });

                    let id_click = entry_id;
                    AnyView::new(view! {
                        row(
                            class = "gds-tree__row",
                            style:padding-left = format!("{pad_left:.0}px"),
                            {..row_attrs},
                            on:click = move |_| {
                                if disabled {
                                    return;
                                }
                                chosen.set(Some(id_click.clone()));
                                if is_folder {
                                    toggle_expand(id_click.clone());
                                }
                                if let Some(cb) = on_activate {
                                    cb.run(id_click.clone());
                                }
                            },
                        ) {
                            {chevron}
                            {checkbox_slot}
                            {entry.swatch_css.map(|css| {
                                AnyView::new(view! {
                                    box(
                                        class = "gds-tree__swatch",
                                        style:background-color = css,
                                        a11y:hidden = true,
                                    ) {}
                                })
                            })}
                            {entry.icon.map(|name| {
                                AnyView::new(view! { Icon(name = name, size = 14.0) })
                            })}
                            text(class = "gds-tree__label") {{label_text}}
                            {entry.badge.map(|badge| {
                                AnyView::new(view! {
                                    text(class = "gds-tree__badge") {{badge}}
                                })
                            })}
                        }
                    })
                }}
            }
        }
    }
}
