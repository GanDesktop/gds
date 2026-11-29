//! Reusable still preview backed by the shared file inspection cache and icon fallback.

use std::cell::RefCell;
use std::rc::Rc;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, on_cleanup_local};
use zgui::view::ChildrenFn;
use zgui::{component, css, view};

use super::file_inspection::{Cache, State, Subscription};
use crate::app::Gds;
use crate::service::file_inspection::{Kind, Request, Source};
use crate::ui::icon::{IconName, IconProps};

const SHEET: &str = css!(
    r#"
    .gds-thumbnail.gds-thumbnail {
        width: 100%;
        height: 100%;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        position: relative;
        overflow: hidden;
    }

    .gds-thumbnail__img {
        width: 100%;
        height: 100%;
        object-fit: contain;
    }

    .gds-thumbnail__fallback {
        width: 100%;
        height: 100%;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: 8px;
        color: var(--gds-muted-foreground);
    }

    .gds-thumbnail__status {
        width: 100%;
        padding: 0px 8px;
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        text-align: center;
        overflow: hidden;
        overflow-wrap: anywhere;
    }
    "#
);

/// Reusable view builder invoked whenever [`Thumbnail`] renders fallback artwork.
#[derive(Clone)]
pub struct ViewFn(ChildrenFn);

impl ViewFn {
    #[must_use]
    pub fn new<V: IntoView + 'static>(build: impl Fn() -> V + 'static) -> Self {
        Self(ChildrenFn::new(move || AnyView::new(build())))
    }

    #[must_use]
    pub fn render(&self) -> AnyView {
        self.0.view()
    }
}

impl<F, V> From<F> for ViewFn
where
    F: Fn() -> V + 'static,
    V: IntoView + 'static,
{
    fn from(build: F) -> Self {
        Self::new(build)
    }
}

impl From<ChildrenFn> for ViewFn {
    fn from(children: ChildrenFn) -> Self {
        Self(children)
    }
}

impl From<ViewFn> for ChildrenFn {
    fn from(view: ViewFn) -> Self {
        view.0
    }
}

fn fallback_icon(kind: Kind) -> IconName {
    match kind {
        Kind::Image => IconName::Image,
        Kind::Video => IconName::FileVideoCamera,
        Kind::Audio => IconName::FileMusic,
        Kind::Directory => IconName::Folder,
        _ => IconName::File,
    }
}

fn status_label(key: &'static str, fallback: &'static str) -> String {
    Gds::try_current().map_or_else(|| fallback.to_owned(), |gds| gds.i18n().text(key))
}

/// Renders a media thumbnail for `source` strictly from cached [`zgui_image::ImageBytes::url`],
/// falling back to `fallback` or a typed [`Icon`] without bypassing `file_inspection` limits.
#[component]
pub fn Thumbnail(
    cache: Cache,
    #[prop(into)] source: Signal<Source, LocalStorage>,
    #[prop(into, optional)] fallback: Option<ViewFn>,
    #[prop(default = false)] show_status: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    if zgui::view::current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet("gds-ui-thumbnail", SHEET);
    }

    let subscription: Rc<RefCell<Option<Subscription>>> = Rc::new(RefCell::new(None));
    let cleanup_subscription = Rc::clone(&subscription);
    on_cleanup_local(move || {
        let prev = cleanup_subscription.borrow_mut().take();
        drop(prev);
    });

    view! {
        box(class = "gds-thumbnail", class = class, {..attrs}) {
            {move || {
                let src = source.get();
                let prev = {
                    let mut slot = subscription.borrow_mut();
                    if slot.as_ref().is_none_or(|active| active.source() != &src) {
                        slot.replace(cache.subscribe(src.clone(), Request::Thumbnail))
                    } else {
                        None
                    }
                };
                drop(prev);
                let snap = subscription
                    .borrow()
                    .as_ref()
                    .expect("thumbnail subscription was just initialized")
                    .snapshot();
                if let State::Ready(bytes) = snap.thumbnail {
                    return AnyView::new(view! {
                        image(class = "gds-thumbnail__img", src = {Some(bytes.url())})
                    });
                }

                let artwork = match (&fallback, &snap.thumbnail) {
                    (Some(custom), _) => custom.render(),
                    (None, State::TooLarge) => {
                        AnyView::new(view! { Icon(name = IconName::ImageOff, size = 32.0) })
                    }
                    (None, _) => {
                        AnyView::new(view! { Icon(name = fallback_icon(src.kind), size = 32.0) })
                    }
                };

                let status = show_status
                    .then(|| match snap.thumbnail {
                        State::NotRequested | State::Unavailable => None,
                        State::Loading => {
                            Some(status_label("gds-thumbnail-loading", "Loading preview…"))
                        }
                        State::TooLarge => Some(status_label(
                            "gds-thumbnail-too-large",
                            "This image is too large to preview",
                        )),
                        State::Failed(_) => {
                            Some(status_label("gds-thumbnail-failed", "Preview unavailable"))
                        }
                        State::Ready(_) => unreachable!("ready thumbnails return above"),
                    })
                    .flatten();

                AnyView::new(view! {
                    column(class = "gds-thumbnail__fallback") {
                        {artwork}
                        {status.map(|label| view! { text(class = "gds-thumbnail__status") {{label}} }.into_view())}
                    }
                })
            }}
        }
    }
}

#[cfg(test)]
mod tests;
