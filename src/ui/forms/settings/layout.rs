use crate::appearance::tokens::SIDEBAR_ICON_SIZE;
use crate::ui::{
    IconName, IconProps, Shortcut,
    frame::WindowDragAreaProps,
    keytips::{self, HintPlacement},
    navigation::NavItemProps,
    shortcut::wrap_shortcut_tooltip,
    sidebar::{SideBarContentProps, SideBarProps, SidebarPresentation},
};
use zgui::vocab::{Key, Modifiers, NamedKey};
use zgui::{include_css, prelude::*, view::install_stylesheet, vocab::Role};

const CSS: &str = include_css!("layout.css");

#[component]
pub fn SubpageToolbarTitle(#[prop(into)] label: Signal<String, LocalStorage>) -> impl IntoView {
    install_stylesheet("gds-settings-layout", CSS);
    view! { WindowDragArea(class="gds-subpage-toolbar-title") {
        text(class="gds-subpage-toolbar-title-text") {{move || label.get()}}
    }}
}

#[component]
pub fn SettingsPage(
    #[prop(into)] heading: Signal<String, LocalStorage>,
    #[prop(default = false)] hide_heading: bool,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_stylesheet("gds-settings-layout", CSS);
    let focus = node_ref.unwrap_or_default();
    let focus_on_mount = zgui::reactive::RenderEffect::new(move |prev: Option<bool>| {
        let mounted = focus.get().is_some();
        if mounted && prev != Some(true) {
            focus.focus();
        }
        mounted
    });
    zgui::reactive::on_cleanup_local(move || drop(focus_on_mount));

    view! { scroll(node_ref=focus, class="gds-settings-content", tabindex=Focus::Sequential, {..attrs}) {
        {(!hide_heading).then(|| view! {
            text(class="gds-settings-heading", a11y:role=Role::Heading, a11y:label=move||heading.get()) {{move||heading.get()}}
        }.into_view())}
        {children.into_view_once()}
    }}
}

#[component]
pub fn SettingSection(
    #[prop(into)] title: Signal<String, LocalStorage>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_stylesheet("gds-settings-layout", CSS);
    view! {
        column(class = "gds-settings-section", {..attrs}) {
            column(class = "gds-settings-section__header") {
                text(class = "gds-settings-section__title", a11y:role = Role::Heading) {{move || title.get()}}
                {description.map(|desc| view! {
                    text(class = "gds-settings-section__description") {{move || desc.get()}}
                }.into_view())}
            }
            {children.into_view_once()}
        }
    }
}

#[component]
pub fn SettingsColumn(children: Children) -> impl IntoView {
    install_stylesheet("gds-settings-layout", CSS);
    view! { column(class="gds-settings-col") { {children.into_view_once()} } }
}

#[component]
pub fn SettingsNavigation(
    #[prop(into)] presentation: Signal<SidebarPresentation, LocalStorage>,
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_stylesheet("gds-settings-layout", CSS);
    view! { SideBar(presentation=presentation,label=label) { SideBarContent {
        column(class="gds-settings-sidebar", {..attrs}) { {children.into_view_once()} }
    }}}
}

#[component]
pub fn SettingsFooter(#[prop(into)] label: Signal<String, LocalStorage>) -> impl IntoView {
    install_stylesheet("gds-settings-layout", CSS);
    view! { text(class="gds-settings-footer") {{move||label.get()}} }
}

fn cycle_shortcut(previous: bool) -> Shortcut {
    let mods = if previous {
        Modifiers::CONTROL | Modifiers::SHIFT
    } else {
        Modifiers::CONTROL
    };
    Shortcut::new(Key::Named(NamedKey::Tab), mods)
}

pub fn adjacent_page(current: usize, count: usize, previous: bool) -> usize {
    if count == 0 {
        return 0;
    }
    (current % count + if previous { count - 1 } else { 1 }) % count
}

pub fn category_shortcut(current: usize, destination: usize, count: usize) -> Option<Shortcut> {
    if count == 0 || current == destination {
        return None;
    }
    [false, true]
        .into_iter()
        .find(|previous| adjacent_page(current, count, *previous) == destination)
        .map(cycle_shortcut)
}

pub fn handle_page_cycle(
    event: &mut zgui::view::EventCx<'_, zgui::view::events::KeyDown>,
    cycle: impl FnOnce(bool),
) {
    if event.repeat || keytips::has_active_modal_scope() {
        return;
    }
    let held = event.modifiers.held();
    if held.control() && !held.alt() && !held.meta() && event.key == Key::Named(NamedKey::Tab) {
        cycle(held.shift());
        event.prevent_default();
        event.stop_propagation();
    }
}

#[component]
pub fn SettingsCategory(
    #[prop(into)] label: Signal<String, LocalStorage>,
    icon: IconName,
    #[prop(into)] selected: Signal<bool, LocalStorage>,
    #[prop(into)] shortcut: Signal<Option<Shortcut>, LocalStorage>,
    on_click: UnsyncCallback<()>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    let item_ref = node_ref.unwrap_or_default();
    let corner_ref = NodeRef::new();
    let presentation = crate::ui::sidebar::SidebarContext::current()
        .map(|context| context.presentation)
        .unwrap_or_else(|| Signal::stored_local(SidebarPresentation::default()));
    for previous in [false, true] {
        let key = cycle_shortcut(previous);
        let enabled =
            Memo::new(move |_| shortcut.get().as_ref() == Some(&cycle_shortcut(previous)));
        keytips::stage_shortcut(
            item_ref,
            key.clone(),
            HintPlacement::Trailing,
            Signal::derive_local(move || enabled.get() && !presentation.get().collapsed()),
        );
        keytips::stage_shortcut(
            corner_ref,
            key,
            HintPlacement::Corner,
            Signal::derive_local(move || enabled.get() && presentation.get().collapsed()),
        );
    }
    let icon_view = AnyView::new(view! {
        Icon(name = icon, size = SIDEBAR_ICON_SIZE)
    });
    let label_view = AnyView::new(view! {
        {move || label.get()}
    });
    let tooltip_label = label;

    let nav_row = view! {
        NavItem(
            node_ref = item_ref,
            selected = selected,
            presentation = presentation,
            icon = icon_view,
            label = label_view,
            tooltip_enabled = false,
            {..attrs},
            a11y:label = move || label.get(),
            on_click = on_click,
        ) {
            box(
                node_ref = corner_ref,
                class = "gds-settings-nav-corner-anchor",
                a11y:hidden = true,
            ) {}
        }
    };

    wrap_shortcut_tooltip(AnyView::new(nav_row), Some(tooltip_label), shortcut)
}
