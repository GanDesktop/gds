//! Shared GDS outer CSD window frame, single-column split toolbar, workspace, and footer.

mod drag;
mod footer;
mod toolbar;
mod workspace;

pub use drag::{WindowDragArea, WindowDragAreaProps};
pub use footer::{Footer, Footer as FrameFooter, FooterProps, FooterProps as FrameFooterProps};
pub use toolbar::{
    Toolbar, Toolbar as FrameToolbar, ToolbarProps, ToolbarProps as FrameToolbarProps,
};
pub use workspace::{
    WorkspaceFrame, WorkspaceFrame as FrameWorkspace, WorkspaceFrame as Workspace,
    WorkspaceFrameProps, WorkspaceFrameProps as FrameWorkspaceProps,
    WorkspaceFrameProps as WorkspaceProps,
};

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, provide_local_context, use_local_context};
use zgui::{component, include_css, view};

use crate::app::Gds;
use crate::appearance::tokens;
use crate::ui::tooltip::GdsTooltipProviderProps;

pub const TOOLBAR_HEIGHT: f32 = tokens::TOOLBAR_HEIGHT;
pub const FOOTER_HEIGHT: f32 = tokens::FOOTER_HEIGHT;
pub(super) const MENU_PADDING: f32 = tokens::CONTENT_PADDING;
pub(super) const STATUS_PADDING: f32 = 18.0;
pub(super) const DIVIDER_WIDTH: f32 = 1.0;

/// Shared single-column boundary propagated from [`Frame`] to [`Toolbar`], [`WorkspaceFrame`], and [`Footer`].
#[derive(Clone, Copy)]
pub struct FrameContext {
    pub sidebar_width: Option<Signal<f32, LocalStorage>>,
}

impl FrameContext {
    #[must_use]
    pub fn current() -> Option<Self> {
        zgui::reactive::is_ui_thread()
            .then(use_local_context::<Self>)
            .flatten()
    }
}

const FRAME_SHEET: &str = "gds-ui-frame";

const FRAME_CSS: &str = include_css!("frame.css");

pub(super) fn install_frame_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(FRAME_SHEET, FRAME_CSS);
}

pub(super) fn vertical_divider(sidebar_width: Option<Signal<f32, LocalStorage>>) -> AnyView {
    let Some(width) = sidebar_width else {
        return AnyView::new(());
    };
    AnyView::new(view! {
        box(
            class = "gds-frame__v-divider",
            a11y:hidden = true,
            style:left = move || Some(format!("{:.2}px", (width.get() - DIVIDER_WIDTH).max(0.0)))
        ) {}
    })
}

const RESIZE_EDGES: [(ResizeEdge, &str); 8] = [
    (ResizeEdge::North, "gds-frame__grip gds-frame__grip--n"),
    (ResizeEdge::South, "gds-frame__grip gds-frame__grip--s"),
    (ResizeEdge::West, "gds-frame__grip gds-frame__grip--w"),
    (ResizeEdge::East, "gds-frame__grip gds-frame__grip--e"),
    (ResizeEdge::NorthWest, "gds-frame__grip gds-frame__grip--nw"),
    (ResizeEdge::NorthEast, "gds-frame__grip gds-frame__grip--ne"),
    (ResizeEdge::SouthWest, "gds-frame__grip gds-frame__grip--sw"),
    (ResizeEdge::SouthEast, "gds-frame__grip gds-frame__grip--se"),
];

fn resize_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::North | ResizeEdge::South => CursorStyle::ResizeNorthSouth,
        ResizeEdge::East | ResizeEdge::West => CursorStyle::ResizeEastWest,
        ResizeEdge::NorthWest | ResizeEdge::SouthEast => CursorStyle::ResizeNorthWestSouthEast,
        _ => CursorStyle::ResizeNorthEastSouthWest,
    }
}

#[component]
fn ResizeGrip(edge: ResizeEdge, class: &'static str) -> impl IntoView {
    let Some(window) = zgui::prelude::try_use_window() else {
        return AnyView::new(());
    };
    let cursor = resize_cursor(edge);
    let resize_handler = window.resize_drag_handler(edge);
    let enter_win = window.clone();
    let leave_win = window;
    AnyView::new(view! {
        box(
            class = class,
            a11y:hidden = true,
            on:pointer_down = resize_handler,
            on:pointer_enter = move |_| enter_win.set_cursor(cursor),
            on:pointer_leave = move |_| leave_win.set_cursor(CursorStyle::Default)
        ) {}
    })
}

/// Outer window shell installing `"gds-appearance"` + `"gds-ui-base"` and propagating single-column
/// `sidebar_width` geometry across [`Toolbar`], [`WorkspaceFrame`], and [`Footer`].
#[component]
pub fn Frame(
    #[prop(into, optional)] sidebar_width: Option<Signal<f32, LocalStorage>>,
    #[prop(default = false)] without_sidebar: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    if let Some(gds) = Gds::try_current() {
        let _ = gds.appearance().install_window_sheet();
    }
    install_frame_stylesheets();

    let resolved_sidebar_width = if without_sidebar {
        None
    } else {
        Some(sidebar_width.unwrap_or_else(|| Signal::stored_local(tokens::SIDEBAR_WIDTH)))
    };
    provide_local_context(FrameContext {
        sidebar_width: resolved_sidebar_width,
    });

    let window = zgui::prelude::try_use_window();
    let frame_node = NodeRef::new();
    let initial_win_size = window.as_ref().map(|w| w.size().get_untracked());
    let observed_w = RwSignal::new_local(
        initial_win_size
            .map(|s| s.width.0)
            .filter(|&w| w > 0.0)
            .unwrap_or(crate::ui::window::INITIAL_WIDTH),
    );
    let observed_h = RwSignal::new_local(
        initial_win_size
            .map(|s| s.height.0)
            .filter(|&h| h > 0.0)
            .unwrap_or(crate::ui::window::INITIAL_HEIGHT),
    );
    if let Some(ref win) = window {
        let win_size = win.size();
        let fx = zgui::reactive::RenderEffect::new(move |_| {
            let size = win_size.get();
            if size.width.0 > 0.0 && (observed_w.get_untracked() - size.width.0).abs() > 0.25 {
                observed_w.set(size.width.0);
            }
            if size.height.0 > 0.0 && (observed_h.get_untracked() - size.height.0).abs() > 0.25 {
                observed_h.set(size.height.0);
            }
        });
        zgui::reactive::on_cleanup_local(move || drop(fx));
    } else {
        let border_size = frame_node.observe_border_size();
        let fx = zgui::reactive::RenderEffect::new(move |_| {
            if let Some(size) = border_size.get() {
                let s = crate::ui::support::node_scale(&frame_node);
                let w = size.width.0 / s;
                let h = size.height.0 / s;
                if w > 0.0 && (observed_w.get_untracked() - w).abs() > 0.25 {
                    observed_w.set(w);
                }
                if h > 0.0 && (observed_h.get_untracked() - h).abs() > 0.25 {
                    observed_h.set(h);
                }
            }
        });
        zgui::reactive::on_cleanup_local(move || drop(fx));
    }
    let width_tier = Signal::derive_local(move || {
        crate::ui::window::WidthTier::from_width(observed_w.get()).as_str()
    });
    let height_tier = Signal::derive_local(move || {
        crate::ui::window::HeightTier::from_height(observed_h.get()).as_str()
    });

    let is_maximized = Signal::derive_local({
        let window = window.clone();
        move || {
            window
                .as_ref()
                .is_some_and(|w| w.maximized().get() || w.fullscreen().get().is_some())
        }
    });
    let is_tiled = Signal::derive_local({
        let window = window.clone();
        move || window.as_ref().is_some_and(|w| w.tiled().get().any())
    });
    let is_server_decorated = Signal::derive_local({
        let window = window.clone();
        move || window.as_ref().is_some_and(|w| w.server_decorated().get())
    });
    let framed = Signal::derive_local(move || {
        !is_maximized.get() && !is_tiled.get() && !is_server_decorated.get()
    });

    let content = if zgui_ui::tooltip::TooltipDelays::current().is_none() {
        AnyView::new(view! {
            GdsTooltipProvider {{children.into_view_once()}}
        })
    } else {
        children.into_view_once()
    };

    let grips = window.is_some().then(|| {
        AnyView::new(view! {
            Show(when = move || framed.get()) {
                for item in move || RESIZE_EDGES, key = |item: &(ResizeEdge, &'static str)| item.1 {
                    ResizeGrip(edge = item.0, class = item.1)
                }
            }
        })
    });

    view! {
        column(
            node_ref = frame_node,
            class = "gds-frame",
            attr:data-width-tier = move || Some(width_tier.get().to_owned()),
            attr:data-height-tier = move || Some(height_tier.get().to_owned()),
            attr:data-maximized = move || is_maximized.get().then(|| "true".to_owned()),
            attr:data-tiled = move || is_tiled.get().then(|| "true".to_owned()),
            attr:data-server-decorated = move || is_server_decorated.get().then(|| "true".to_owned()),
            class = class,
            {..attrs}
        ) {
            box(class = "gds-frame-content") {
                {content}
            }
            {grips}
        }
    }
}

#[cfg(test)]
mod tests;
