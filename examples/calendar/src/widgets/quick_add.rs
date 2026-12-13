//! Inline collapsible Quick-Add bar (`Ctrl+K` / `/`) with live parsed preview chips.

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    view::install_stylesheet,
    vocab::{Key, NamedKey},
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::OccurrenceSpan,
    features::{
        formatting::{accent_css, format_span_summary},
        workspace_state::CalendarController,
    },
    shared::time::{format_date_weekday_md, format_reminder_minutes, format_time},
};

const SHEET: &str = "gds-calendar-quick-add";
const CSS: &str = include_css!("quick_add.css");

#[component]
pub fn QuickAddBar(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let input_ref = NodeRef::new();
    let focus_fx = RenderEffect::new(move |prev: Option<bool>| {
        let open = controller.quick_add_open.get();
        if open && prev != Some(true) {
            input_ref.focus();
        }
        open
    });
    on_cleanup_local(move || drop(focus_fx));

    let value_binding = Binding::controlled(
        Signal::derive_local(move || controller.quick_add_text.get()),
        move |next: String| controller.quick_add_text.set(next),
    );

    let preview = Signal::derive_local(move || {
        let raw = controller.quick_add_text.get();
        controller.preview_quick_add(&raw)
    });

    view! {
        {move || {
            if !controller.quick_add_open.get() {
                return AnyView::new(());
            }
            AnyView::new(view! {
                column(class = "cal-qa-bar") {
                    row(class = "cal-qa-row") {
                        InputField(
                            class = "cal-qa-input",
                            node_ref = input_ref,
                            value = value_binding,
                            compact = true,
                            clearable = true,
                            leading_icon = IconName::Sparkles,
                            placeholder = Signal::derive_local(|| text("cal-quick-add-placeholder")),
                            label = Signal::derive_local(|| text("cal-quick-add")),
                            on_clear = UnsyncCallback::new(move |()| {
                                controller.quick_add_text.set(String::new());
                            }),
                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                match ev.key {
                                    Key::Named(NamedKey::Enter) => {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        controller.commit_quick_add();
                                    }
                                    Key::Named(NamedKey::Escape) => {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        controller.quick_add_open.set(false);
                                    }
                                    _ => {}
                                }
                            },
                        )
                        Button(
                            variant = ButtonVariant::Default,
                            size = ButtonSize::Sm,
                            icon = IconName::Plus,
                            disabled = Signal::derive_local(move || preview.get().is_none()),
                            on:click = move |_| {
                                controller.commit_quick_add();
                            },
                        ) { {text("cal-add")} }
                        IconButton(
                            icon = IconName::X,
                            size = ButtonSize::IconSm,
                            label = text("cal-close-quick-add"),
                            on:click = move |_| controller.quick_add_open.set(false),
                        )
                    }
                    {move || {
                        let Some(parsed) = preview.get() else {
                            return AnyView::new(view! {
                                row(class = "cal-qa-hints") {
                                    text(class = "cal-qa-hint") { {text("cal-quick-add-hint")} }
                                }
                            });
                        };
                        let zone = controller.display_zone();
                        let use_24h = controller.use_24h();
                        let span = parsed.timing.in_zone(zone);
                        let when_label = match &span {
                            OccurrenceSpan::AllDay { .. } => format_span_summary(&span, use_24h),
                            OccurrenceSpan::Timed { start, end } => {
                                let s = start.naive_local();
                                let e = end.naive_local();
                                format!(
                                    "{} · {} – {}",
                                    format_date_weekday_md(s.date()),
                                    format_time(s.time(), use_24h),
                                    format_time(e.time(), use_24h)
                                )
                            }
                        };
                        let cal = controller.collection_for(&parsed.calendar_id);
                        let cal_name = cal
                            .as_ref()
                            .map(|c| c.display_name.clone())
                            .unwrap_or_else(|| parsed.calendar_id.to_string());
                        let cal_accent = cal
                            .as_ref()
                            .map(|c| accent_css(c.color.hex))
                            .unwrap_or_else(|| "#3B82F6".to_owned());
                        let location = parsed.location.clone();
                        let reminder = parsed
                            .reminder
                            .and_then(|r| r.minutes_before_start())
                            .map(format_reminder_minutes);
                        let title = parsed.title.clone();
                        AnyView::new(view! {
                            row(class = "cal-qa-preview") {
                                row(class = "cal-qa-chip cal-qa-chip--title") {
                                    Icon(name = IconName::Calendar, size = 12.0)
                                    text(class = "cal-qa-chip-text") { {title} }
                                }
                                row(class = "cal-qa-chip") {
                                    Icon(name = IconName::Clock, size = 12.0, class = "cal-muted")
                                    text(class = "cal-qa-chip-text cal-tabular") { {when_label} }
                                }
                                row(class = "cal-qa-chip") {
                                    box(class = "cal-dot", style:background-color = cal_accent) {}
                                    text(class = "cal-qa-chip-text") { {cal_name} }
                                }
                                {location.map(|loc| {
                                    AnyView::new(view! {
                                        row(class = "cal-qa-chip") {
                                            Icon(name = IconName::Globe, size = 12.0, class = "cal-muted")
                                            text(class = "cal-qa-chip-text") { {loc} }
                                        }
                                    })
                                })}
                                {reminder.map(|rem| {
                                    AnyView::new(view! {
                                        row(class = "cal-qa-chip") {
                                            Icon(name = IconName::Bell, size = 12.0, class = "cal-muted")
                                            text(class = "cal-qa-chip-text cal-tabular") { {rem} }
                                        }
                                    })
                                })}
                            }
                        })
                    }}
                }
            })
        }}
    }
}
