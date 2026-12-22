//! Accessible interactive hyperlink modeled after GPUI Kit `Link` and Mantine `Anchor`.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};

const LINK_SHEET: &str = "gds-ui-link";
const LINK_CSS: &str = include_css!("link.css");

fn install_link_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(LINK_SHEET, LINK_CSS);
    }
}

/// Visual emphasis tone for [`Link`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkTone {
    #[default]
    Primary,
    Muted,
    Danger,
}

impl LinkTone {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Muted => "muted",
            Self::Danger => "danger",
        }
    }
}

/// Interactive hyperlink with keyboard activation, hover underline, and optional external indicator.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Link(
    #[prop(into, optional)] href: Option<Signal<String, LocalStorage>>,
    #[prop(default = LinkTone::Primary)] tone: LinkTone,
    #[prop(default = false)] external: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(optional)] on_open: Option<UnsyncCallback<String>>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_link_stylesheet();

    let activate = move || {
        if disabled.get_untracked() {
            return;
        }
        let target = href.map(|sig| sig.get_untracked()).unwrap_or_default();
        if let Some(cb) = on_open {
            cb.run(target);
        }
    };

    let mut a11y = A11yBinding::new(Role::Link).disabled(move || disabled.get());
    if let Some(lbl) = label {
        a11y = a11y.label(move || lbl.get());
    } else if let Some(url) = href {
        a11y = a11y.description(move || url.get());
    }

    let own = Attrs::new()
        .attribute(AttrName::new("data-tone"), Some(tone.as_str().to_owned()))
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .state(UiState::DISABLED, move || disabled.get())
        .a11y_from(a11y);

    view! {
        control(
            class = "gds-link",
            tabindex = move || if disabled.get() { Focus::Programmatic } else { Focus::Sequential },
            {..own},
            class = class,
            {..attrs},
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                activate();
            },
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                    ev.prevent_default();
                    ev.stop_propagation();
                    activate();
                }
            },
        ) {
            box(class = "gds-link__text") {
                {children.into_view_once()}
            }
            {external.then(|| AnyView::new(view! {
                Icon(name = IconName::ExternalLink, size = 12.0, class = "gds-link__ext")
            }))}
        }
    }
}
