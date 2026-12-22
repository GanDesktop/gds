//! Unified Spotlight Command Palette (`Ctrl+K`) built on shared GDS [`CommandPalette`](gds::ui::CommandPalette).

use gds::{
    i18n::text_untracked as text,
    ui::{CommandPaletteItem, CommandPaletteProps as SharedCommandPaletteProps, IconName},
};
use zgui::{component, prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::Binding;

use crate::{entities::PaletteAction, features::workspace_state::CalendarController};

fn action_icon(action: &PaletteAction) -> IconName {
    match action {
        PaletteAction::SelectEvent { .. } => IconName::Calendar,
        PaletteAction::QuickAdd { .. } => IconName::Sparkles,
        PaletteAction::SwitchView(_) => IconName::Eye,
        PaletteAction::GoToday => IconName::Clock,
        PaletteAction::NewEvent => IconName::Plus,
        PaletteAction::ToggleCalendar(_) => IconName::Calendar,
        PaletteAction::SyncAll => IconName::RefreshCw,
        PaletteAction::OpenTasks => IconName::Check,
        PaletteAction::OpenSettings => IconName::Settings,
        PaletteAction::ImportFile => IconName::Upload,
        PaletteAction::ToggleLowNoise => IconName::Eye,
    }
}

fn category_label(category: &'static str) -> String {
    match category {
        "quick-add" => text("cal-cp-cat-quick-add"),
        "event" => text("cal-cp-cat-event"),
        "calendar" => text("cal-cp-cat-calendar"),
        _ => text("cal-cp-cat-action"),
    }
}

#[component]
pub fn CommandPalette(controller: CalendarController) -> impl IntoView {
    let query = RwSignal::new_local(String::new());
    let raw_items = Signal::derive_local(move || controller.search_palette_items(&query.get()));

    let palette_items = Signal::derive_local(move || {
        raw_items
            .get()
            .into_iter()
            .enumerate()
            .map(|(idx, item)| {
                CommandPaletteItem::new(idx.to_string(), item.title)
                    .subtitle(item.subtitle)
                    .category(category_label(item.category))
                    .icon(action_icon(&item.action))
            })
            .collect::<Vec<_>>()
    });

    let open_bind = Binding::controlled(
        Signal::derive_local(move || controller.command_palette_open.get()),
        move |next: bool| controller.command_palette_open.set(next),
    );
    let query_bind = Binding::controlled(
        Signal::derive_local(move || query.get()),
        move |next: String| query.set(next),
    );

    view! {
        SharedCommandPalette(
            open = open_bind,
            generation = controller.command_palette_gen,
            title = Signal::derive_local(|| text("cal-cp-title")),
            description = Signal::derive_local(|| text("cal-cp-desc")),
            placeholder = Signal::derive_local(|| text("cal-cp-placeholder")),
            empty_text = Signal::derive_local(|| text("cal-cp-empty")),
            footer_hint = Signal::derive_local(|| text("cal-cp-hint")),
            query = query_bind,
            items = palette_items,
            on_select = UnsyncCallback::new(move |id: String| {
                let idx = id.parse::<usize>().ok();
                let chosen = raw_items.with_untracked(|list| {
                    idx.and_then(|i| list.get(i))
                        .or_else(|| list.first())
                        .map(|it| it.action.clone())
                });
                if let Some(action) = chosen {
                    controller.execute_palette_action(action);
                }
            }),
        )
    }
}
