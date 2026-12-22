//! Non-modal inline 1-line quick-create popover anchored to a timeline click or drag-selection,
//! built on shared GDS [`RectPopover`](gds::ui::RectPopover).

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps, PopoverRect, RectPopoverProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
    },
};
use zgui::{
    component,
    prelude::*,
    reactive::{RenderEffect, on_cleanup_local},
    view,
    vocab::{Key, NamedKey},
};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::{
    entities::{DragCreatePlan, Rect},
    features::workspace_state::CalendarController,
    shared::time::{format_duration_minutes, format_minutes_of_day},
};

#[derive(Clone, Debug)]
pub(super) struct InlineCreateState {
    pub plan: DragCreatePlan,
    pub anchor: Rect,
    pub generation: u64,
}

#[component]
pub(super) fn InlineCreatePopover(
    controller: CalendarController,
    state: RwSignal<Option<InlineCreateState>, LocalStorage>,
) -> impl IntoView {
    let title_text = RwSignal::new_local(String::new());
    let input_ref = NodeRef::new();

    let focus_fx = RenderEffect::new(move |prev_gen: Option<Option<u64>>| {
        let cur_gen = state.with(|st| st.as_ref().map(|s| s.generation));
        if cur_gen.is_some() && cur_gen != prev_gen.flatten() {
            title_text.set(String::new());
            input_ref.focus();
        }
        cur_gen
    });
    on_cleanup_local(move || drop(focus_fx));

    let anchor_bind = Binding::controlled(
        Signal::derive_local(move || {
            state.with(|st| {
                st.as_ref().map(|s| {
                    PopoverRect::new(s.anchor.x, s.anchor.y, s.anchor.width, s.anchor.height)
                })
            })
        }),
        move |next: Option<PopoverRect>| {
            if next.is_none() {
                state.set(None);
            }
        },
    );
    let generation =
        Signal::derive_local(move || state.with(|st| st.as_ref().map_or(0, |s| s.generation)));
    let title_binding = Binding::controlled(
        Signal::derive_local(move || title_text.get()),
        move |next: String| title_text.set(next),
    );
    let submit_disabled = Signal::derive_local(move || title_text.with(|s| s.trim().is_empty()));

    view! {
        RectPopover(
            anchor = anchor_bind,
            placement = Signal::stored_local(Placement::new(Side::Right, Align::Start)),
            offset = 8.0,
            generation = generation,
            label = Signal::derive_local(|| text("cal-inline-create-label")),
            class = "cal-tl-inline-create-card",
        ) {
            {move || {
                let Some(active) = state.get() else {
                    return AnyView::new(());
                };
                let use_24h = controller.use_24h();
                let dur_min = active.plan.end_minute.saturating_sub(active.plan.start_minute);
                let range_label = format!(
                    "{}–{} · {}",
                    format_minutes_of_day(active.plan.start_minute, use_24h),
                    format_minutes_of_day(active.plan.end_minute, use_24h),
                    format_duration_minutes(i64::from(dur_min))
                );
                let enter_timing = active.plan.timing.clone();
                let add_timing = active.plan.timing.clone();
                let details_timing = active.plan.timing.clone();

                AnyView::new(view! {
                    column(class = "cal-tl-inline-create__content") {
                        row(class = "cal-tl-inline-create__head") {
                            row(class = "cal-tl-inline-create__range-wrap") {
                                Icon(name = IconName::Clock, size = 12.0, class = "cal-muted")
                                text(class = "cal-tl-inline-create__range cal-tabular cal-ellipsis") {
                                    {range_label}
                                }
                            }
                            IconButton(
                                icon = IconName::X,
                                size = ButtonSize::IconXs,
                                label = text("cal-close"),
                                on:click = move |_| state.set(None),
                            )
                        }
                        InputField(
                            class = "cal-tl-inline-create__input",
                            node_ref = input_ref,
                            value = title_binding,
                            compact = true,
                            placeholder = Signal::derive_local(|| text("cal-inline-create-placeholder")),
                            label = Signal::derive_local(|| text("cal-inline-create-label")),
                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                match ev.key {
                                    Key::Named(NamedKey::Enter) => {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        let title = title_text.get_untracked();
                                        if controller.create_event_from_timing(
                                            title,
                                            enter_timing.clone(),
                                        ) {
                                            state.set(None);
                                        }
                                    }
                                    Key::Named(NamedKey::Escape) => {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        state.set(None);
                                    }
                                    _ => {}
                                }
                            },
                        )
                        row(class = "cal-tl-inline-create__actions") {
                            Button(
                                variant = ButtonVariant::Ghost,
                                size = ButtonSize::Xs,
                                on:click = move |_| {
                                    let title = title_text.get_untracked();
                                    state.set(None);
                                    controller.open_create_with_timing(
                                        title,
                                        details_timing.clone(),
                                    );
                                },
                            ) { {text("cal-inline-create-details")} }
                            row(class = "cal-tl-inline-create__confirm") {
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Xs,
                                    on:click = move |_| state.set(None),
                                ) { {text("cal-cancel")} }
                                Button(
                                    variant = ButtonVariant::Default,
                                    size = ButtonSize::Xs,
                                    icon = IconName::Plus,
                                    disabled = submit_disabled,
                                    on:click = move |_| {
                                        let title = title_text.get_untracked();
                                        if controller.create_event_from_timing(
                                            title,
                                            add_timing.clone(),
                                        ) {
                                            state.set(None);
                                        }
                                    },
                                ) { {text("cal-add")} }
                            }
                        }
                    }
                })
            }}
        }
    }
}
