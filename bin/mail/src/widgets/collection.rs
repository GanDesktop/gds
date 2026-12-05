//! Shared surfaces for the mail collections. The viewport stays addressable for row focus and history.
use gds::ui::{IconName, IconProps, list::ListSurfaceProps};
use zgui::{component, prelude::*};
use zgui_ui::{
    EmptyContentProps, EmptyHeaderProps, EmptyMediaProps, EmptyMediaVariant, EmptyProps,
    EmptyTitleProps,
};

#[component]
pub(crate) fn MailList(
    #[prop(optional)] viewport: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    view! {
        ListSurface {
            scroll(class = "gds-list-surface__scroll", node_ref = viewport.unwrap_or_default()) {
                column(class = "gds-list-surface__items", class = class, style:min-height = "100%", {..attrs}) {
                    {children.into_view_once()}
                }
            }
        }
    }
}

pub(crate) fn empty(icon: IconName, label: String, action: Option<AnyView>) -> AnyView {
    AnyView::new(view! {
        Empty {
            EmptyHeader {
                EmptyMedia(variant = EmptyMediaVariant::Icon) { Icon(name = icon, size = 24.) }
                EmptyTitle(a11y:role = zgui::vocab::Role::Status) {{label}}
            }
            {action.map(|action| view! { EmptyContent {{action}} }.into_view())}
        }
    })
}
