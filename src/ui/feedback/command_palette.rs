//! Unified Spotlight Command Palette (`Ctrl+K`) modeled after GPUI Kit `Command` over [`ModalDialog`](crate::ui::dialog::ModalDialog).

#[cfg(test)]
mod tests;

use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, RenderEffect, RwSignal, Signal, StoredValue, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{ScrollBehavior, ScrollTarget, current_host};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, include_css, view};
use zgui_ui_primitives::Binding;

use crate::ui::badge::{TagProps, TagSize, TagTone};
use crate::ui::dialog::{
    DialogDescriptionProps, DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
};
use crate::ui::empty::EmptyStateProps;
use crate::ui::field::InputFieldProps;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::kbd::{KbdGroupProps, KbdProps};

const PALETTE_SHEET: &str = "gds-ui-command-palette";
const PALETTE_CSS: &str = include_css!("command_palette.css");

fn install_palette_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(PALETTE_SHEET, PALETTE_CSS);
    }
}

/// One searchable entry displayed in [`CommandPalette`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPaletteItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub category: Option<String>,
    pub icon: Option<IconName>,
    pub shortcut: Vec<String>,
}

impl CommandPaletteItem {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            category: None,
            icon: None,
            shortcut: Vec::new(),
        }
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        let text = subtitle.into();
        self.subtitle = (!text.is_empty()).then_some(text);
        self
    }

    #[must_use]
    pub fn category(mut self, category: impl Into<String>) -> Self {
        let text = category.into();
        self.category = (!text.is_empty()).then_some(text);
        self
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn shortcut(mut self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.shortcut = keys.into_iter().map(Into::into).collect();
        self
    }
}

/// Computes the next highlighted index in a palette list when pressing Up/Down/Home/End.
#[must_use]
pub fn next_palette_index(current: usize, len: usize, key: &Key) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let clamped = current.min(len - 1);
    match key {
        Key::Named(NamedKey::ArrowDown) => Some((clamped + 1) % len),
        Key::Named(NamedKey::ArrowUp) => Some((clamped + len - 1) % len),
        Key::Named(NamedKey::Home) => Some(0),
        Key::Named(NamedKey::End) => Some(len - 1),
        _ => None,
    }
}

/// Reusable modal Spotlight command palette with keyboard navigation, category tags, and keycaps.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn CommandPalette(
    #[prop(into)] open: Binding<bool>,
    #[prop(into, default = Signal::stored_local(0_u64))] generation: Signal<u64, LocalStorage>,
    #[prop(into)] title: Signal<String, LocalStorage>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(into)] placeholder: Signal<String, LocalStorage>,
    #[prop(into)] empty_text: Signal<String, LocalStorage>,
    #[prop(into, optional)] footer_hint: Option<Signal<String, LocalStorage>>,
    #[prop(into)] query: Binding<String>,
    #[prop(into)] items: Signal<Vec<CommandPaletteItem>, LocalStorage>,
    on_select: UnsyncCallback<String>,
    #[prop(into, optional)] class: Classes,
) -> impl IntoView {
    install_palette_stylesheet();

    let selected_idx = RwSignal::new_local(0usize);
    let input_ref = NodeRef::new();
    let list_ref = NodeRef::new();
    let item_refs = StoredValue::new_local(Vec::<NodeRef>::new());
    let active_idx = Signal::derive_local(move || {
        selected_idx
            .get()
            .min(items.with(Vec::len).saturating_sub(1))
    });

    let reset_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (open.get().unwrap_or(false), generation.get());
        if state.0 && prev != Some(state) {
            query.write(String::new());
            selected_idx.set(0);
            input_ref.focus();
        }
        state
    });
    on_cleanup_local(move || drop(reset_fx));

    let query_bind = Binding::controlled(
        Signal::derive_local(move || query.get().unwrap_or_default()),
        move |next: String| {
            query.write(next);
            selected_idx.set(0);
        },
    );

    view! {
        ModalDialog(
            open = open,
            size = DialogSize::Md,
            generation = generation,
            class = "gds-command-palette",
            class = class,
        ) {
            DialogHeader {
                DialogTitle { {move || title.get()} }
                {description.map(|desc| {
                    AnyView::new(view! { DialogDescription { {move || desc.get()} } })
                })}
            }
            column(class = "gds-command-palette__body") {
                InputField(
                    node_ref = input_ref,
                    value = query_bind,
                    compact = true,
                    clearable = true,
                    leading_icon = IconName::Search,
                    placeholder = placeholder,
                    label = title,
                    input_attrs = Attrs::new().a11y_from(
                        A11yBinding::unspecified()
                            .controls(list_ref)
                            .active_descendant(move || {
                                if items.with(Vec::len) == 0 {
                                    return zgui::vocab::NodeId(0);
                                }
                                let idx = active_idx.get();
                                item_refs
                                    .try_with_value(|refs| {
                                        refs.get(idx).and_then(|node_ref| node_ref.get())
                                    })
                                    .flatten()
                                    .map_or(zgui::vocab::NodeId(0), |id| {
                                        zgui::vocab::NodeId(id.as_u64())
                                    })
                            }),
                    ),
                    on_clear = UnsyncCallback::new(move |()| {
                        query.write(String::new());
                        selected_idx.set(0);
                    }),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if let Some(next) =
                            next_palette_index(selected_idx.get_untracked(), items.with_untracked(Vec::len), &ev.key)
                        {
                            ev.prevent_default();
                            ev.stop_propagation();
                            selected_idx.set(next);
                            if let Some(row_ref) =
                                item_refs.try_with_value(|refs| refs.get(next).copied()).flatten()
                            {
                                row_ref.scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
                            }
                            return;
                        }
                        match ev.key {
                            Key::Named(NamedKey::Enter) => {
                                ev.prevent_default();
                                ev.stop_propagation();
                                let idx = selected_idx.get_untracked();
                                let chosen = items.with_untracked(|list| {
                                    list.get(idx).or_else(|| list.first()).map(|it| it.id.clone())
                                });
                                if let Some(id) = chosen {
                                    on_select.run(id);
                                }
                            }
                            Key::Named(NamedKey::Escape) => {
                                ev.prevent_default();
                                ev.stop_propagation();
                                open.write(false);
                            }
                            _ => {}
                        }
                    },
                )
                scroll(class = "gds-command-palette__scroll") {
                    column(
                        node_ref = list_ref,
                        class = "gds-command-palette__list",
                        a11y:role = Role::ListBox,
                        a11y:label = move || title.get(),
                    ) {
                        {move || {
                            let list = items.get();
                            if list.is_empty() {
                                item_refs.try_update_value(Vec::clear);
                                return vec![AnyView::new(view! {
                                    EmptyState(
                                        icon = IconName::Search,
                                        icon_size = 20.0,
                                        description = empty_text,
                                        compact = true,
                                    )
                                })];
                            }
                            let mut refs = Vec::with_capacity(list.len());
                            let rows = list
                                .into_iter()
                                .enumerate()
                                .map(|(idx, item)| {
                                    let row_ref = NodeRef::new();
                                    refs.push(row_ref);
                                    let id_click = item.id;
                                    let title_text = item.title;
                                    let subtitle = item.subtitle;
                                    let category = item.category;
                                    let icon = item.icon;
                                    let shortcut = item.shortcut;
                                    AnyView::new(view! {
                                        row(
                                            node_ref = row_ref,
                                            class = "gds-command-palette__item",
                                            attr:data-active = move || {
                                                (idx == active_idx.get()).then(|| "true".to_owned())
                                            },
                                            a11y:role = Role::ListBoxOption,
                                            a11y:selected = move || idx == active_idx.get(),
                                            a11y:label = title_text.clone(),
                                            on:pointer_enter = move |_| selected_idx.set(idx),
                                            on:click = move |_| on_select.run(id_click.clone()),
                                        ) {
                                            {icon.map(|name| {
                                                AnyView::new(view! {
                                                    box(class = "gds-command-palette__icon", a11y:hidden = true) {
                                                        Icon(name = name, size = 14.0)
                                                    }
                                                })
                                            })}
                                            column(class = "gds-command-palette__text") {
                                                text(class = "gds-command-palette__title") {{title_text}}
                                                {subtitle.map(|sub| {
                                                    AnyView::new(view! {
                                                        text(class = "gds-command-palette__subtitle") {{sub}}
                                                    })
                                                })}
                                            }
                                            row(class = "gds-command-palette__trailing") {
                                                {(!shortcut.is_empty()).then(|| {
                                                    let keys: Vec<AnyView> = shortcut
                                                        .into_iter()
                                                        .map(|k| AnyView::new(view! { Kbd {{k}} }))
                                                        .collect();
                                                    AnyView::new(view! { KbdGroup {{keys}} })
                                                })}
                                                {category.map(|cat| {
                                                    AnyView::new(view! {
                                                        Tag(tone = TagTone::Default, size = TagSize::Xs) {{cat}}
                                                    })
                                                })}
                                            }
                                        }
                                    })
                                })
                                .collect::<Vec<_>>();
                            item_refs.try_update_value(|slot| *slot = refs);
                            rows
                        }}
                    }
                }
                {footer_hint.map(|hint| {
                    AnyView::new(view! {
                        row(class = "gds-command-palette__footer") {
                            text {{move || hint.get()}}
                        }
                    })
                })}
            }
        }
    }
}
