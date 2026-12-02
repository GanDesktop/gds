//! Sibling image filmstrip sidebar with thumbnail navigation and wheel stepping.

use gds::{
    appearance::tokens,
    i18n::text,
    ui::{
        IconButtonProps, IconName, button::ButtonSize, sidebar::SidebarPresentation,
        thumbnail::ThumbnailProps,
    },
};
use zgui::{component, view, vocab::Role};

use crate::shared::sort::{CatalogSortDirection, CatalogSortKey};

use super::{
    super::{commands::Command, *},
    toolbar::button,
};

#[component]
pub(super) fn Filmstrip(
    page: Page,
    presentation: Signal<SidebarPresentation, LocalStorage>,
) -> impl IntoView {
    let w = page.window();
    let cache = w.cache.clone();
    let window = try_use_window();
    let window_height = Signal::derive_local(move || {
        window
            .as_ref()
            .map(|win| win.size().get().height.0)
            .unwrap_or(600.)
    });
    let rail = Memo::new(move |_| presentation.get().collapsed());
    let capacity = Memo::new(move |_| {
        let is_rail = rail.get();
        let row_height = if is_rail { 42. } else { 54. };
        let chrome_height = if is_rail { 84. } else { 116. };
        ((window_height.get() - tokens::TOOLBAR_HEIGHT - tokens::FOOTER_HEIGHT - chrome_height)
            / (row_height + 4.))
            .floor()
            .max(1.) as usize
    });
    let prefs_state = w.prefs.state();
    let current_sort = Memo::new(move |_| prefs_state.with(|p| p.catalog_sort));
    let sort_bar = move || {
        (!rail.get()).then(|| {
            let dir_icon = Signal::derive_local(move || match current_sort.get().direction {
                CatalogSortDirection::Ascending => IconName::ArrowUp,
                CatalogSortDirection::Descending => IconName::ArrowDown,
            });
            let dir_label = Signal::derive_local(move || match current_sort.get().direction {
                CatalogSortDirection::Ascending => text("sort-direction-asc"),
                CatalogSortDirection::Descending => text("sort-direction-desc"),
            });
            let sort_chip = |key: CatalogSortKey, label_key: &'static str| {
                let selected = move || current_sort.get().key == key;
                view! {
                    control(
                        class = "images-chip images-sort-chip",
                        class:images-chip-selected = selected,
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:toggled_on = selected,
                        a11y:label = move || text(label_key),
                        on:click = move |_| {
                            let cur = current_sort.get_untracked();
                            page.set_catalog_sort(cur.select_key(key));
                        },
                    ) {
                        text { {move || text(label_key)} }
                    }
                }
            };
            view! {
                row(class = "images-filmstrip-sort") {
                    row(class = "images-style-options") {
                        {sort_chip(CatalogSortKey::Name, "sort-by-name")}
                        {sort_chip(CatalogSortKey::Modified, "sort-by-modified")}
                        {sort_chip(CatalogSortKey::Size, "sort-by-size")}
                    }
                    IconButton(
                        icon = dir_icon,
                        size = ButtonSize::IconSm,
                        label = dir_label,
                        on:click = move |_| {
                            let cur = current_sort.get_untracked();
                            page.set_catalog_sort(cur.toggled_direction());
                        },
                    )
                }
            }
        })
    };
    let can_step = Memo::new(move |_| {
        page.window().catalog_version.track();
        page.read(|s| s.catalog.can_step_prev())
    });
    let scroll_delta = Cell::new(0.0_f32);
    let track_rows = move || {
        page.window().catalog_version.track();
        let cap = capacity.get();
        let (entries, current) = page.read(|s| {
            let (_, slice) = s.catalog.visible_window(cap);
            (slice.to_vec(), s.catalog.current_path().cloned())
        });
        entries
            .into_iter()
            .map(|entry| {
                let path = entry.path;
                let name = entry.meta.display_name.to_string();
                let subtitle = entry.meta.subtitle.to_string();
                let active = current.as_ref() == Some(&path);
                let source = workflows::inspection_source(&path, &entry.meta);
                AnyView::new(view! {
                    control(
                        class = "images-entry",
                        class:images-active = active,
                        a11y:role = Role::Button,
                        a11y:label = name.clone(),
                        tabindex = Focus::Sequential,
                        on:click = move |_| page.open_path(path.clone()),
                    ) {
                        box(class = "images-thumb") {
                            Thumbnail(cache = cache.clone(), source = Signal::stored_local(source))
                        }
                        column(
                            class = "images-entry-label",
                            class:images-hidden = move || rail.get(),
                            style:opacity = move || Some(format!("{:.3}", presentation.get().label_opacity())),
                        ) {
                            text {{name}}
                            text(class = "images-muted") {{subtitle}}
                        }
                    }
                })
            })
            .collect::<Vec<_>>()
    };

    view! {
        column(
            class = "images-filmstrip",
            class:images-rail = move || rail.get(),
            on:wheel = move |ev: &mut EventCx<'_, zgui::view::events::Wheel>| {
                if !can_step.get_untracked() {
                    return;
                }
                let dy = ev.delta.to_pixels(zgui::geom::CssPx(48.)).height.0;
                let last = scroll_delta.get();
                let next = if last.signum() == dy.signum() {
                    last + dy
                } else {
                    dy
                };
                scroll_delta.set(next);
                if next.abs() >= 40.
                    && !page.is_loading_untracked()
                    && !page.window().confirm.is_open_untracked()
                    && !gds::ui::keytips::has_active_modal_scope()
                {
                    scroll_delta.set(0.);
                    page.action(if next > 0. {
                        Command::Next
                    } else {
                        Command::Prev
                    });
                }
                ev.prevent_default();
            },
        ) {
            {sort_bar}
            {move || can_step.get().then(|| button(page, Command::Prev))}
            column(class = "images-filmstrip-track") {
                {track_rows}
            }
            {move || can_step.get().then(|| button(page, Command::Next))}
        }
    }
}
