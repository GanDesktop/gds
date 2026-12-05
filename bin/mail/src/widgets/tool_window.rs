//! Common native window for account tools opened alongside the mailbox.
use gds::ui::{
    FrameProps, Shortcut,
    page::{PageContentProps, PageNoticeProps},
    window::TitleBarProps,
};
use zgui::prelude::*;
use zgui::view::events;
use zgui::vocab::{Key, Modifiers, NamedKey};

#[component]
pub(crate) fn ToolWindow(
    title: String,
    status: Signal<String, LocalStorage>,
    #[prop(optional)] actions: Option<AnyView>,
    #[prop(optional)] overlay: Option<AnyView>,
    children: Children,
) -> impl IntoView {
    zgui::view::install_stylesheet("gds-mail-tool-window", include_str!("tool_window.css"));
    let window = try_use_window();
    let content = NodeRef::new();
    if let Some(clock) = zgui::view::Timers::current() {
        drop(clock.request_frame(move |_| {
            if content.is_bound() {
                content.focus();
            }
        }));
    }
    let ctrl_w = Shortcut::new(Key::character("w"), Modifiers::CONTROL);
    let close = move |ev: &mut zgui::view::EventCx<'_, events::KeyDown>| {
        let shortcut = (ev.key == Key::Named(NamedKey::Escape) && ev.modifiers.is_empty())
            || ctrl_w.matches(&ev.key, ev.modifiers)
            || ctrl_w.matches(&ev.key_without_modifiers, ev.modifiers);
        if shortcut
            && !ev.repeat
            && !gds::ui::keytips::has_active_modal_scope()
            && let Some(win) = &window
        {
            ev.stop_propagation();
            ev.prevent_default();
            win.close();
        }
    };
    view! {
        Frame(without_sidebar = true, on:key_down = close) {
            TitleBar(title = title, trailing = move || AnyView::new(actions))
            PageContent(a11y:role=Role::Main) {
                {move || (!status.with(String::is_empty)).then(|| view! {
                    PageNotice(class="mail-tool-notice", a11y:role=Role::Status, a11y:label=move||status.get()) {
                        text {{move || status.get()}}
                    }
                }.into_view())}
                scroll(node_ref=content, class="mail-tool-scroll", tabindex=Focus::Sequential) {
                    column(class="mail-tool-body") {{children.into_view_once()}}
                }
            }
            {overlay}
        }
    }
}
