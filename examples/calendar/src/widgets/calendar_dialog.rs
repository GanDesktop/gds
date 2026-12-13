//! Secondary modals: New Calendar collection, `.ics` Import Preview, and Go to Date (`G`).

use chrono::{Datelike as _, Duration, Weekday};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, IconProps,
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
        field::InputFieldProps,
    },
};
use zgui::{
    component, include_css,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    view::install_stylesheet,
    vocab::{Key, NamedKey, Role},
};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::{CalendarId, PaletteRole},
    features::{
        formatting::{PRESET_COLORS, accent_css, format_span_summary},
        workspace_state::CalendarController,
    },
    shared::time::{
        format_date_full, format_date_input, format_event_count, parse_date_input, shift_months,
    },
};

const SHEET: &str = "gds-calendar-aux-dialogs";
const CSS: &str = include_css!("calendar_dialog.css");

#[component]
pub fn NewCalendarDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let name = RwSignal::new_local(String::new());
    let selected_role = RwSignal::new_local(PaletteRole::Purple);

    let reset_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (
            controller.new_calendar_open.get(),
            controller.new_calendar_gen.get(),
        );
        if state.0 && prev != Some(state) {
            name.set(String::new());
            selected_role.set(PaletteRole::Purple);
        }
        state
    });
    on_cleanup_local(move || drop(reset_fx));

    let disabled = Signal::derive_local(move || name.with(|n| n.trim().is_empty()));
    let name_bind = Binding::controlled(
        Signal::derive_local(move || name.get()),
        move |v: String| name.set(v),
    );

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm {
            let role = selected_role.get_untracked();
            let rgb = PRESET_COLORS
                .iter()
                .find(|(r, _, _)| *r == role)
                .map(|(_, _, rgb)| *rgb)
                .unwrap_or_else(|| role.reference());
            controller.create_calendar(name.get_untracked(), role, rgb);
        }
    });

    view! {
        ModalDialog(
            open = controller.new_calendar_open,
            size = DialogSize::Sm,
            generation = controller.new_calendar_gen,
            disabled = disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-new-calendar")} }
                DialogDescription { {move || text("cal-new-calendar-desc")} }
            }
            column(class = "cal-aux-body") {
                column(class = "cal-aux-field") {
                    text(class = "cal-aux-label") { {move || text("cal-calendar-name")} }
                    InputField(
                        value = name_bind,
                        compact = true,
                        placeholder = Signal::derive_local(|| text("cal-calendar-name-ph")),
                        label = Signal::derive_local(|| text("cal-calendar-name")),
                    )
                }
                column(class = "cal-aux-field") {
                    text(class = "cal-aux-label") { {move || text("cal-calendar-color")} }
                    row(class = "cal-aux-swatches") {
                        {move || {
                            let active = selected_role.get();
                            PRESET_COLORS
                                .iter()
                                .map(|&(role, label, rgb)| {
                                    let hex = accent_css(rgb);
                                    let is_active = role == active;
                                    AnyView::new(view! {
                                        box(
                                            class = "cal-aux-swatch",
                                            class:cal-aux-swatch-active = is_active,
                                            style:background-color = hex,
                                            a11y:role = Role::Button,
                                            a11y:label = label.to_owned(),
                                            on:click = move |_| selected_role.set(role),
                                        ) {
                                            {is_active.then(|| AnyView::new(view! {
                                                Icon(name = IconName::Check, size = 12.0, class = "cal-aux-swatch-check")
                                            }))}
                                        }
                                    })
                                })
                                .collect::<Vec<_>>()
                        }}
                    }
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-create")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                    disabled = disabled,
                )
            }
        }
    }
}

#[component]
pub fn GoToDateDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let input_val = RwSignal::new_local(String::new());
    let sync_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (
            controller.go_to_date_open.get(),
            controller.go_to_date_gen.get(),
        );
        if state.0 && prev != Some(state) {
            input_val.set(format_date_input(controller.anchor_date.get_untracked()));
        }
        state
    });
    on_cleanup_local(move || drop(sync_fx));

    let parsed = Signal::derive_local(move || parse_date_input(&input_val.get()));
    let disabled = Signal::derive_local(move || parsed.get().is_none());

    let date_bind = Binding::controlled(
        Signal::derive_local(move || input_val.get()),
        move |v: String| input_val.set(v),
    );

    let commit_jump = move || {
        if let Some(date) = parse_date_input(&input_val.get_untracked()) {
            controller.go_to_date_open.set(false);
            controller.subpage.set(None);
            controller.select_date(date);
            controller.status_text.set(format_date_full(date));
        }
    };

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm {
            commit_jump();
        }
    });

    view! {
        ModalDialog(
            open = controller.go_to_date_open,
            size = DialogSize::Sm,
            generation = controller.go_to_date_gen,
            disabled = disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-goto-title")} }
                DialogDescription { {move || text("cal-goto-desc")} }
            }
            column(class = "cal-aux-body") {
                column(class = "cal-aux-field") {
                    InputField(
                        class = "cal-tabular",
                        value = date_bind,
                        compact = true,
                        leading_icon = IconName::Calendar,
                        placeholder = Signal::derive_local(|| text("cal-goto-placeholder")),
                        label = Signal::derive_local(|| text("cal-goto-title")),
                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                            if ev.key == Key::Named(NamedKey::Enter) {
                                ev.prevent_default();
                                ev.stop_propagation();
                                commit_jump();
                            }
                        },
                    )
                    box {
                        {move || match parsed.get() {
                            Some(d) => AnyView::new(view! {
                                text(class = "cal-goto-preview cal-tabular") { {format_date_full(d)} }
                            }),
                            None => AnyView::new(view! {
                                text(class = "cal-goto-invalid") { {text("cal-goto-invalid")} }
                            }),
                        }}
                    }
                }
                row(class = "cal-goto-chips") {
                    {move || {
                        let base = controller.today();
                        let days_to_mon = match base.weekday() {
                            Weekday::Mon => 7,
                            Weekday::Tue => 6,
                            Weekday::Wed => 5,
                            Weekday::Thu => 4,
                            Weekday::Fri => 3,
                            Weekday::Sat => 2,
                            Weekday::Sun => 1,
                        };
                        let chips = [
                            (text("cal-today"), base),
                            (text("cal-goto-tomorrow"), base + Duration::days(1)),
                            (text("cal-goto-next-mon"), base + Duration::days(days_to_mon)),
                            (text("cal-goto-plus-month"), shift_months(base, 1)),
                            (text("cal-goto-plus-year"), shift_months(base, 12)),
                        ];
                        chips
                            .into_iter()
                            .map(|(label, target)| {
                                AnyView::new(view! {
                                    row(
                                        class = "cal-goto-chip",
                                        a11y:role = Role::Button,
                                        a11y:label = format!("{label} ({})", format_date_input(target)),
                                        on:click = move |_| input_val.set(format_date_input(target)),
                                    ) {
                                        text(class = "cal-goto-chip-text cal-tabular") { {label} }
                                    }
                                })
                            })
                            .collect::<Vec<_>>()
                    }}
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-goto-action")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                    disabled = disabled,
                )
            }
        }
    }
}

#[component]
pub fn ImportIcsDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let target_cal = RwSignal::new_local(String::new());
    let sync_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (controller.import_open.get(), controller.import_gen.get());
        if state.0
            && prev != Some(state)
            && let Some(preview) = controller.import_preview.get_untracked()
        {
            target_cal.set(preview.target_calendar.as_str().to_owned());
        }
        state
    });
    on_cleanup_local(move || drop(sync_fx));

    let cal_bind = Binding::controlled(
        Signal::derive_local(move || target_cal.get()),
        move |v: String| target_cal.set(v),
    );

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm {
            let target = target_cal
                .get_untracked()
                .parse::<CalendarId>()
                .unwrap_or_else(|_| controller.default_writable_calendar());
            controller.commit_import(target);
        }
    });

    view! {
        ModalDialog(
            open = controller.import_open,
            size = DialogSize::Md,
            generation = controller.import_gen,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("cal-import-ics")} }
                DialogDescription {
                    {move || {
                        controller
                            .import_preview
                            .with(|p| {
                                p.as_ref()
                                    .map(|i| {
                                        format!(
                                            "{} · {}",
                                            i.source_label,
                                            format_event_count(i.document.events.len())
                                        )
                                    })
                                    .unwrap_or_default()
                            })
                    }}
                }
            }
            column(class = "cal-aux-body") {
                column(class = "cal-aux-field") {
                    text(class = "cal-aux-label") { {move || text("cal-import-into")} }
                    Select(value = cal_bind) {
                        SelectTrigger { SelectValue() }
                        SelectContent {
                            {move || {
                                controller
                                    .collections()
                                    .into_iter()
                                    .filter(|c| !c.read_only)
                                    .map(|c| {
                                        let id = c.id.as_str().to_owned();
                                        let name = c.display_name.clone();
                                        AnyView::new(view! {
                                            SelectItem(value = id, text = name.clone()) { {name} }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }
                }
                column(class = "cal-aux-import-list") {
                    {move || {
                        let Some(preview) = controller.import_preview.get() else {
                            return Vec::new();
                        };
                        let zone = controller.display_zone();
                        let use_24h = controller.use_24h();
                        preview
                            .document
                            .events
                            .into_iter()
                            .take(5)
                            .map(|ev| {
                                let span = ev.timing.in_zone(zone);
                                let when = format_span_summary(&span, use_24h);
                                AnyView::new(view! {
                                    column(class = "cal-aux-import-card") {
                                        text(class = "cal-aux-import-title") { {ev.summary} }
                                        text(class = "cal-aux-import-meta cal-tabular") { {when} }
                                        {(!ev.location.is_empty()).then(|| AnyView::new(view! {
                                            text(class = "cal-aux-import-meta") { {ev.location} }
                                        }))}
                                    }
                                })
                            })
                            .collect::<Vec<_>>()
                    }}
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("cal-import-action")),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                )
            }
        }
    }
}
