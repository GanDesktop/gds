//! Shared virtualized dropdown state, scrolling, row shell, and viewport list used by
//! [`super::SearchChoiceField`], [`super::SearchChoiceButton`], and [`super::TimePickerField`].

use zgui::geom::{DevicePx, Point};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Memo, RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local,
};
use zgui::view::{
    AttrName, ClassName, CustomPropertyName, Either, ScrollBehavior, ScrollTarget, ShowProps,
};
use zgui::vocab::{HasPopup, Live, Role, UiState};
use zgui::{component, view};
use zgui_ui::{OverlayState, Virtualize};

use super::prevent_trigger_blur;
use crate::app::Gds;
use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::node_scale;

const DEFAULT_ROW_HEIGHT: f32 = 32.0;
const MIN_ROW_HEIGHT: f32 = 28.0;
const POPUP_OVERSCAN: usize = 3;

/// Computes the typography-scaled logical row height for virtualized dropdown options.
#[must_use]
fn scaled_dropdown_row_height() -> f32 {
    Gds::try_current().map_or(DEFAULT_ROW_HEIGHT, |gds| {
        gds.appearance()
            .typography()
            .scaled(DEFAULT_ROW_HEIGHT)
            .round()
            .max(MIN_ROW_HEIGHT)
    })
}

/// Imperative scroll request consumed once the virtualized dropdown viewport has measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScrollRequest {
    None,
    Top,
    CenterIndex(usize),
    RevealIndex(usize),
}

/// Computes the target logical Y scroll offset for `req`, or `None` when already satisfied.
#[must_use]
pub(super) fn target_scroll_offset(
    req: ScrollRequest,
    row_height: f32,
    port_height: f32,
    current_y: f32,
) -> Option<f32> {
    match req {
        ScrollRequest::None => None,
        ScrollRequest::Top => (current_y > 0.5).then_some(0.0),
        ScrollRequest::CenterIndex(index) => {
            let row_top = index as f32 * row_height;
            let centered = (row_top - (port_height - row_height) * 0.5).max(0.0);
            ((centered - current_y).abs() > 0.5).then_some(centered)
        }
        ScrollRequest::RevealIndex(index) => {
            let row_top = index as f32 * row_height;
            let row_bottom = row_top + row_height;
            if row_top < current_y {
                Some(row_top)
            } else if row_bottom > current_y + port_height {
                Some((row_bottom - port_height).max(0.0))
            } else {
                None
            }
        }
    }
}

/// Shared reactive overlay, active-option tracking, and scroll-request state for virtualized
/// combobox dropdowns.
#[derive(Clone, Copy)]
pub(super) struct VirtualDropdownState {
    pub(super) surface: OverlayState,
    count: Signal<usize, LocalStorage>,
    active_index: RwSignal<Option<usize>, LocalStorage>,
    pub(super) resolved_active: Memo<Option<usize>>,
    active_node: RwSignal<Option<NodeRef>, LocalStorage>,
    scroll_req: RwSignal<ScrollRequest, LocalStorage>,
    row_size: Signal<f32, LocalStorage>,
    pub(super) disabled: Signal<bool, LocalStorage>,
}

impl VirtualDropdownState {
    pub(super) fn new(
        count: Signal<usize, LocalStorage>,
        disabled: Signal<bool, LocalStorage>,
        on_close: impl Fn() + 'static,
    ) -> Self {
        let active_node: RwSignal<Option<NodeRef>, LocalStorage> = RwSignal::new_local(None);
        let surface = OverlayState::uncontrolled(
            false,
            Some(UnsyncCallback::new(move |open: bool| {
                if !open {
                    on_close();
                    active_node.try_set(None);
                }
            })),
        );
        let active_index = RwSignal::new_local(Some(0));
        let resolved_active = Memo::new(move |_| {
            let len = count.get();
            if len == 0 {
                None
            } else {
                Some(active_index.get().unwrap_or(0).min(len - 1))
            }
        });
        let scroll_req = RwSignal::new_local(ScrollRequest::None);
        let row_size = Signal::derive_local(scaled_dropdown_row_height);

        let disable_watch = RenderEffect::new(move |_| {
            if disabled.get() && surface.is_open_untracked() {
                surface.close();
            }
        });
        on_cleanup_local(move || drop(disable_watch));

        Self {
            surface,
            count,
            active_index,
            resolved_active,
            active_node,
            scroll_req,
            row_size,
            disabled,
        }
    }

    pub(super) fn open_at(self, target: Option<usize>) {
        self.active_index.set(target);
        self.scroll_req
            .set(target.map_or(ScrollRequest::Top, ScrollRequest::CenterIndex));
        self.surface.open();
    }

    pub(super) fn reset_to_top(self) {
        let has_any = self.count.get_untracked() > 0;
        self.active_index.set(has_any.then_some(0));
        self.scroll_req.set(ScrollRequest::Top);
    }

    pub(super) fn hover_index(self, index: usize) {
        if !self.disabled.get_untracked() && self.active_index.get_untracked() != Some(index) {
            self.active_index.set(Some(index));
        }
    }

    pub(super) fn step_wrap(self, delta: isize) {
        let len = self.count.get_untracked();
        if len == 0 {
            return;
        }
        let next = match self.resolved_active.get_untracked() {
            Some(at) => (at as isize + delta).rem_euclid(len as isize) as usize,
            None if delta >= 0 => 0,
            None => len - 1,
        };
        self.active_index.set(Some(next));
        self.scroll_req.set(ScrollRequest::RevealIndex(next));
    }

    pub(super) fn step_page(self, down: bool, page_rows: usize) {
        let len = self.count.get_untracked();
        if len == 0 {
            return;
        }
        let current = self.resolved_active.get_untracked().unwrap_or(0);
        let next = if down {
            current.saturating_add(page_rows).min(len - 1)
        } else {
            current.saturating_sub(page_rows)
        };
        self.active_index.set(Some(next));
        self.scroll_req.set(ScrollRequest::RevealIndex(next));
    }

    pub(super) fn jump_end(self, last: bool) {
        let len = self.count.get_untracked();
        if len == 0 {
            return;
        }
        let next = if last { len - 1 } else { 0 };
        self.active_index.set(Some(next));
        self.scroll_req.set(ScrollRequest::RevealIndex(next));
    }

    pub(super) fn combobox_a11y(self, display: impl Fn() -> String + 'static) -> A11yBinding {
        A11yBinding::new(Role::ComboBox)
            .has_popup(HasPopup::Listbox)
            .expanded(move || self.surface.is_open())
            .controls(self.surface.content())
            .value(move || zgui::vocab::SharedString::from(display()))
            .active_descendant(move || {
                self.active_node
                    .get()
                    .and_then(|node_ref| node_ref.get())
                    .map_or(zgui::vocab::NodeId(0), |id| {
                        zgui::vocab::NodeId(id.as_u64())
                    })
            })
    }
}

/// Shared listbox option row with active-descendant synchronization, check indicator, hover
/// highlighting, and focus-preserving pointer activation.
#[allow(clippy::too_many_arguments)]
#[component]
pub(super) fn VirtualDropdownRow(
    dropdown: VirtualDropdownState,
    index: usize,
    item_class: &'static str,
    chosen: Memo<bool>,
    a11y_label: Signal<String, LocalStorage>,
    on_pick: UnsyncCallback<usize>,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    let row_ref = NodeRef::new();
    let is_active = Memo::new(move |_| dropdown.resolved_active.get() == Some(index));

    let active_effect = RenderEffect::new(move |_| {
        if is_active.get() {
            if dropdown.active_node.get_untracked() != Some(row_ref) {
                dropdown.active_node.set(Some(row_ref));
            }
        } else if dropdown.active_node.get_untracked() == Some(row_ref) {
            dropdown.active_node.set(None);
        }
    });
    on_cleanup_local(move || {
        drop(active_effect);
        if dropdown.active_node.try_get_untracked().flatten() == Some(row_ref) {
            dropdown.active_node.try_set(None);
        }
    });

    let total = dropdown.count;
    let own = Attrs::new()
        .class_toggle(ClassName::new("zui-select__item"), true)
        .class_toggle(ClassName::new(item_class), true)
        .attribute(AttrName::new("data-index"), Some(index.to_string()))
        .attribute(AttrName::new("data-state"), move || {
            Some(if chosen.get() { "checked" } else { "unchecked" }.to_owned())
        })
        .attribute(AttrName::new("data-active"), move || {
            is_active.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-disabled"), move || {
            dropdown.disabled.get().then(|| "true".to_owned())
        })
        .state(UiState::CHECKED, move || chosen.get())
        .state(UiState::DISABLED, move || dropdown.disabled.get())
        .a11y_from(
            A11yBinding::new(Role::ListBoxOption)
                .label(move || a11y_label.get())
                .selected(move || chosen.get())
                .disabled(move || dropdown.disabled.get())
                .step(move |a11y| {
                    let len = total.try_get().unwrap_or_default().max(index + 1);
                    a11y.set_position(index + 1, len)
                }),
        );

    view! {
        box(
            node_ref = row_ref,
            on:pointer_down = prevent_trigger_blur,
            on:click = move |_| {
                on_pick.run(index);
            },
            on:pointer_enter = move |_| dropdown.hover_index(index),
            {..own},
            {..attrs},
        ) {
            box(class = "zui-select__indicator") {
                Show(when = move || chosen.get(), fallback = || ()) {
                    Icon(name = IconName::Check, size = 14.0)
                }
            }
            {children.into_view_once()}
        }
    }
}

fn render_scroll_viewport(
    viewport: NodeRef,
    list_class: &'static str,
    items_class: &'static str,
    list_attrs: Attrs,
    window: Signal<zgui_ui::VirtualWindow, LocalStorage>,
    render_row: UnsyncCallback<usize, AnyView>,
) -> impl IntoView {
    view! {
        scroll(
            node_ref = viewport,
            class = list_class,
            {..list_attrs}
        ) {
            column(
                class = items_class,
                style:padding-top = move || window.try_get().map(|w| format!("{}px", w.lead)),
                style:padding-bottom = move || window.try_get().map(|w| format!("{}px", w.trail)),
            ) {
                for index in move || window.try_get().map(|w| w.indices()).unwrap_or_default(),
                    key = |index: &usize| *index
                {
                    {render_row.run(index)}
                }
            }
        }
    }
}

/// Shared virtualized scrollable popup viewport with scroll-request reconciliation and optional
/// empty-state banner.
#[allow(clippy::too_many_arguments)]
#[component]
pub(super) fn VirtualDropdownList(
    dropdown: VirtualDropdownState,
    list_class: &'static str,
    items_class: &'static str,
    row_height_var: &'static str,
    max_list_height: f32,
    #[prop(optional)] empty_text: Option<Signal<String, LocalStorage>>,
    render_row: UnsyncCallback<usize, AnyView>,
) -> impl IntoView {
    let viewport = NodeRef::new();
    let scroll_pos = viewport.observe_scroll();
    let seen = Virtualize::new(viewport, dropdown.count, dropdown.row_size, POPUP_OVERSCAN);
    let window = Signal::derive_local(move || seen.window());

    let scroll_effect = RenderEffect::new(move |_| {
        let req = dropdown.scroll_req.get();
        if req == ScrollRequest::None || viewport.get().is_none() {
            return;
        }
        let pos = scroll_pos.get();
        let scale = node_scale(&viewport);
        let row_h = dropdown.row_size.get_untracked().max(1.0);
        let measured_port = pos.scrollport.height.0 / scale;
        let cur_y = pos.offset.y.0 / scale;
        let effective_port = if measured_port > 0.0 {
            measured_port
        } else {
            max_list_height
        };

        if let Some(target_y) = target_scroll_offset(req, row_h, effective_port, cur_y) {
            viewport.scroll_to(
                ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(target_y * scale))),
                ScrollBehavior::Instant,
            );
        }
        if measured_port > 0.0 || matches!(req, ScrollRequest::Top) {
            dropdown.scroll_req.set(ScrollRequest::None);
        }
    });
    on_cleanup_local(move || drop(scroll_effect));

    let list_attrs = Attrs::new()
        .custom_property(CustomPropertyName::new(row_height_var), move || {
            dropdown.row_size.try_get().map(|size| format!("{size}px"))
        });

    if let Some(empty_text) = empty_text {
        let is_empty = Memo::new(move |_| dropdown.count.get() == 0);
        Either::Left(
            view! {
                Show(when = move || !is_empty.get(), fallback = || ()) {
                    {render_scroll_viewport(
                        viewport,
                        list_class,
                        items_class,
                        list_attrs.clone(),
                        window,
                        render_row,
                    )}
                }
                Show(when = move || is_empty.get(), fallback = || ()) {
                    box(
                        class = "zui-combobox__empty",
                        a11y:live = Live::Polite,
                    ) {
                        {move || empty_text.get()}
                    }
                }
            }
            .into_view(),
        )
    } else {
        Either::Right(
            render_scroll_viewport(
                viewport,
                list_class,
                items_class,
                list_attrs,
                window,
                render_row,
            )
            .into_view(),
        )
    }
}
