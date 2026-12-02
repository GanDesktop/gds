use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo, RenderEffect, RwSignal, StoredValue, UnsyncCallback};
use zgui::view::Either;
use zgui::vocab::{Key, NamedKey, Orientation, PointerButton};
use zgui::{component, view};

use crate::ui::support::node_css_bounds;
use crate::ui::tooltip::HintTooltipProps;

use super::{KEY_STEP, SplitContext, SplitRange, SplitVariant, State};

#[derive(Clone, Copy, Debug)]
struct DragOrigin {
    start_y: f32,
    start_value: f32,
}

#[derive(Clone, Copy, Debug)]
enum SplitKeyAction {
    StepUp,
    StepDown,
    Home,
    End,
}

struct InteractiveHandleConfig {
    drag_start: RwSignal<Option<DragOrigin>, LocalStorage>,
    value: Signal<f32, LocalStorage>,
    range: Signal<SplitRange, LocalStorage>,
    label: Option<Signal<String, LocalStorage>>,
    class: Classes,
    on_drag_start: Option<UnsyncCallback<()>>,
    on_drag_to: UnsyncCallback<f32>,
    on_drag_end: UnsyncCallback<()>,
    on_key_action: UnsyncCallback<SplitKeyAction>,
    visuals: AnyView,
}

fn render_interactive_handle(cfg: InteractiveHandleConfig) -> AnyView {
    let window = zgui::prelude::try_use_window();
    let enter_win = window.clone();
    let leave_win = window;

    let drag_start = cfg.drag_start;
    let value = cfg.value;
    let range = cfg.range;
    let tip = cfg.label;
    let a11y_label = Signal::derive_local(move || {
        tip.map(|sig| sig.get())
            .unwrap_or_else(|| "Resize split".to_owned())
    });

    let semantics = A11yBinding::new(Role::Splitter)
        .orientation(Orientation::Vertical)
        .label(move || zgui::vocab::SharedString::from(a11y_label.get()))
        .numeric_value(move || f64::from(value.get()))
        .step(move |a11y| {
            let bounds = range.get();
            a11y.numeric_range(f64::from(bounds.min), f64::from(bounds.max))
                .numeric_step(f64::from(KEY_STEP))
        });

    let own = Attrs::new()
        .attribute(zgui::view::AttrName::new("data-dragging"), move || {
            drag_start.get().is_some().then(|| "true".to_owned())
        })
        .a11y_from(semantics);

    let on_drag_start = cfg.on_drag_start;
    let on_drag_to = cfg.on_drag_to;
    let on_drag_end = cfg.on_drag_end;
    let on_key_action = cfg.on_key_action;

    let handle_control = view! {
        control(
            class = "gds-split__handle",
            class = cfg.class,
            tabindex = Focus::Sequential,
            on:pointer_down = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerDown>| {
                if ev.button != Some(PointerButton::Primary) || !ev.primary {
                    return;
                }
                if let Some(ref cb) = on_drag_start {
                    cb.run(());
                }
                drag_start.set(Some(DragOrigin {
                    start_y: ev.position.y.0,
                    start_value: value.get_untracked(),
                }));
                ev.capture_pointer();
                ev.stop_propagation();
            },
            on:pointer_move = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerMove>| {
                let Some(origin) = drag_start.get_untracked() else {
                    return;
                };
                let delta_y = origin.start_y - ev.position.y.0;
                on_drag_to.run(origin.start_value + delta_y);
            },
            on:pointer_up = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerUp>| {
                if drag_start.get_untracked().is_some() {
                    drag_start.set(None);
                    ev.release_pointer();
                    on_drag_end.run(());
                }
            },
            on:pointer_cancel = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerCancel>| {
                if drag_start.get_untracked().is_some() {
                    drag_start.set(None);
                    ev.release_pointer();
                    on_drag_end.run(());
                }
            },
            on:pointer_enter = move |_| {
                if let Some(ref win) = enter_win {
                    win.set_cursor(CursorStyle::ResizeNorthSouth);
                }
            },
            on:pointer_leave = move |_| {
                if drag_start.get_untracked().is_none()
                    && let Some(ref win) = leave_win
                {
                    win.set_cursor(CursorStyle::Default);
                }
            },
            on:key_down = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::KeyDown>| {
                if !ev.modifiers.is_empty() {
                    return;
                }
                let action = match ev.key {
                    Key::Named(NamedKey::ArrowUp) => SplitKeyAction::StepUp,
                    Key::Named(NamedKey::ArrowDown) => SplitKeyAction::StepDown,
                    Key::Named(NamedKey::Home) => SplitKeyAction::Home,
                    Key::Named(NamedKey::End) => SplitKeyAction::End,
                    _ => return,
                };
                ev.prevent_default();
                ev.stop_propagation();
                on_key_action.run(action);
            },
            {..own}
        ) {
            {cfg.visuals}
        }
    };

    if let Some(tip) = tip {
        AnyView::new(view! {
            HintTooltip(text = tip, trigger_class = "gds-split__trigger") {{handle_control}}
        })
    } else {
        AnyView::new(view! {
            box(class = "gds-split__trigger") {{handle_control}}
        })
    }
}

/// Interactive divider handle for [`super::VerticalSplit`].
#[component]
pub fn SplitHandle(state: State, #[prop(into, optional)] class: Classes) -> impl IntoView {
    super::install_split_stylesheets();
    let ctx = use_local_context::<SplitContext>();
    let container = ctx.as_ref().map(|c| c.container);
    let label = ctx
        .as_ref()
        .and_then(|c| c.label.clone())
        .map(Signal::stored_local);
    let on_commit = ctx.and_then(|c| c.on_commit);

    let drag_start: RwSignal<Option<DragOrigin>, LocalStorage> = RwSignal::new_local(None);
    let usable_height = move || -> Option<f32> {
        let node = container?;
        let css_h = node_css_bounds(&node)?.size.height.0;
        (css_h > 0.0).then_some((css_h - 1.0).max(0.0))
    };

    let options = state.options();
    let width_sig = state.width();
    let collapsed_sig = state.collapsed();
    let value = Signal::derive_local(move || {
        if collapsed_sig.get() {
            0.0
        } else {
            width_sig.get()
        }
    });
    let range = Signal::stored_local(SplitRange {
        min: options.min,
        max: options.max,
    });

    render_interactive_handle(InteractiveHandleConfig {
        drag_start,
        value,
        range,
        label,
        class,
        on_drag_start: None,
        on_drag_to: UnsyncCallback::new(move |next| state.resize_to(next, usable_height())),
        on_drag_end: UnsyncCallback::new(move |()| {
            if let Some(ref cb) = on_commit {
                cb.run(state.commit_size());
            }
        }),
        on_key_action: UnsyncCallback::new(move |action| {
            match action {
                SplitKeyAction::StepUp => state.step_by(KEY_STEP, usable_height()),
                SplitKeyAction::StepDown => state.step_by(-KEY_STEP, usable_height()),
                SplitKeyAction::Home => state.snap_min(usable_height()),
                SplitKeyAction::End => state.snap_max(usable_height()),
            }
            if let Some(ref cb) = on_commit {
                cb.run(state.commit_size());
            }
        }),
        visuals: AnyView::new(view! {
            box(class = "gds-split__line", a11y:hidden = true) {}
        }),
    })
}

/// Standalone `1px` hairline / `9px` hit-target horizontal resize divider for multi-section
/// vertical stacks (such as collapsible sidebar panes), supporting pointer capture, `12px`
/// keyboard stepping (`↑` / `↓` / `Home` / `End`), localized tooltips, and `Role::Splitter`.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn SplitDivider(
    value: Signal<f32, LocalStorage>,
    range: Signal<SplitRange, LocalStorage>,
    #[prop(default = SplitVariant::Hairline)] variant: SplitVariant,
    #[prop(into, optional)] resizable: Option<Signal<bool, LocalStorage>>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] on_drag_start: Option<UnsyncCallback<()>>,
    on_change: UnsyncCallback<f32>,
    #[prop(optional)] on_commit: Option<UnsyncCallback<f32>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    super::install_split_stylesheets();
    let is_resizable = Memo::new(move |_| resizable.is_none_or(|sig| sig.get()));
    let drag_start: RwSignal<Option<DragOrigin>, LocalStorage> = RwSignal::new_local(None);
    let cancel_drag_effect = RenderEffect::new(move |_| {
        if !is_resizable.get() && drag_start.get_untracked().is_some() {
            drag_start.set(None);
            if let Some(ref cb) = on_commit {
                cb.run(range.get_untracked().clamp(value.get_untracked()));
            }
        }
    });
    let _cancel_drag_effect = StoredValue::new_local(cancel_drag_effect);
    let variant_class = match variant {
        SplitVariant::Hairline => "",
        SplitVariant::Subtle => "gds-split__handle-slot--subtle",
    };

    view! {
        box(
            class = "gds-split__handle-slot",
            class = variant_class,
            class = class,
            {..attrs}
        ) {
            {{move || {
                if !is_resizable.get() {
                    Either::Left(view! {
                        box(class = "gds-split__passive-line", a11y:hidden = true) {}
                    })
                } else {
                    Either::Right(render_interactive_handle(InteractiveHandleConfig {
                        drag_start,
                        value,
                        range,
                        label,
                        class: Classes::default(),
                        on_drag_start,
                        on_drag_to: UnsyncCallback::new(move |next| {
                            on_change.run(range.get_untracked().clamp(next));
                        }),
                        on_drag_end: UnsyncCallback::new(move |()| {
                            let committed = range.get_untracked().clamp(value.get_untracked());
                            if let Some(ref cb) = on_commit {
                                cb.run(committed);
                            }
                        }),
                        on_key_action: UnsyncCallback::new(move |action| {
                            let bounds = range.get_untracked();
                            let cur = value.get_untracked();
                            let next = match action {
                                SplitKeyAction::StepUp => bounds.clamp(cur + KEY_STEP),
                                SplitKeyAction::StepDown => bounds.clamp(cur - KEY_STEP),
                                SplitKeyAction::Home => bounds.min,
                                SplitKeyAction::End => bounds.max,
                            };
                            on_change.run(next);
                            if let Some(ref cb) = on_commit {
                                cb.run(next);
                            }
                        }),
                        visuals: AnyView::new(view! {
                            {(variant == SplitVariant::Hairline).then(|| view! {
                                box(class = "gds-split__line", a11y:hidden = true) {}
                            })}
                            box(class = "gds-split__grip", a11y:hidden = true) {}
                        }),
                    }))
                }
            }}}
        }
    }
}
