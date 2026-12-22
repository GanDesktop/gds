//! Multi-pane resizable layout panels with GDS hairline handles over `zgui_ui::Resizable*`.

pub use zgui_ui_primitives::Orientation as ResizableOrientation;

use zgui::prelude::*;
use zgui::reactive::UnsyncCallback;
use zgui::view::current_host;
use zgui::{component, include_css, view};
use zgui_ui::{
    ResizableHandleProps as ZuiResizableHandleProps,
    ResizablePanelGroupProps as ZuiResizablePanelGroupProps,
    ResizablePanelProps as ZuiResizablePanelProps, ResizableStyle,
};

const ZUI_RESIZABLE_SHEET: &str = "zui-resizable";
const RESIZABLE_SHEET: &str = "gds-ui-resizable";
const RESIZABLE_CSS: &str = include_css!("resizable.css");

fn install_resizable_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_RESIZABLE_SHEET, ResizableStyle::CSS);
        zgui::view::install_stylesheet(RESIZABLE_SHEET, RESIZABLE_CSS);
    }
}

/// Multi-pane resizable container coordinating proportional shares across child [`ResizablePanel`]s.
#[component]
pub fn ResizablePanelGroup(
    #[prop(default = ResizableOrientation::Horizontal)] direction: ResizableOrientation,
    #[prop(optional)] on_change: Option<UnsyncCallback<Vec<f64>>>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_resizable_stylesheet();
    view! {
        ZuiResizablePanelGroup(
            direction = direction,
            on_change = on_change,
            label = label,
            node_ref = node_ref,
            class = "gds-resizable",
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// One proportional pane inside a [`ResizablePanelGroup`].
#[allow(clippy::too_many_arguments)]
#[component]
pub fn ResizablePanel(
    #[prop(default = 0.0)] default_size: f64,
    #[prop(default = 0.0)] min_size: f64,
    #[prop(default = 100.0)] max_size: f64,
    #[prop(default = 0.0)] min_pixels: f64,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_resizable_stylesheet();
    view! {
        ZuiResizablePanel(
            default_size = default_size,
            min_size = min_size,
            max_size = max_size,
            min_pixels = min_pixels,
            label = label,
            class = "gds-resizable__panel",
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// Draggable hairline divider between two adjacent [`ResizablePanel`] items with keyboard stepping
/// and optional double-click reset callback.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn ResizableHandle(
    #[prop(default = 5.0)] step: f64,
    #[prop(default = false)] with_handle: bool,
    #[prop(into, optional)] label: Option<String>,
    #[prop(optional)] on_reset: Option<UnsyncCallback<()>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_resizable_stylesheet();
    let handle_attrs = if let Some(reset) = on_reset {
        attrs.listener(
            events::DOUBLE_CLICK,
            zgui::vocab::ListenerOptions::DEFAULT,
            move |_ev: &mut EventCx<'_, events::DoubleClick>| {
                reset.run(());
            },
        )
    } else {
        attrs
    };
    view! {
        ZuiResizableHandle(
            step = step,
            with_handle = with_handle,
            label = label,
            class = "gds-resizable__handle",
            class = class,
            {..handle_attrs}
        )
    }
}
