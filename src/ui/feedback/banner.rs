//! Calm flat inline status & warning banners for GDS workspaces and subpages.
//!
//! Renders a single-pass `--gds-surface` strip bordered by `1px solid var(--gds-border)` with a
//! `3px` semantic left accent bar, optional leading icon, concise summary/detail slot, and
//! right-aligned trailing actions.

use zgui::prelude::*;
use zgui::reactive::LocalStorage;
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};

const BANNER_SHEET: &str = "gds-ui-banner";

/// Semantic severity tone for [`InlineBanner`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BannerTone {
    #[default]
    Info,
    Success,
    Warning,
    Error,
    Muted,
}

impl BannerTone {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Muted => "muted",
        }
    }

    #[must_use]
    pub const fn default_icon(self) -> IconName {
        match self {
            Self::Info | Self::Muted => IconName::Info,
            Self::Success => IconName::CircleCheck,
            Self::Warning => IconName::TriangleAlert,
            Self::Error => IconName::CircleAlert,
        }
    }

    #[must_use]
    pub const fn role(self) -> Role {
        match self {
            Self::Warning | Self::Error => Role::Alert,
            Self::Info | Self::Success | Self::Muted => Role::Status,
        }
    }
}

const BANNER_CSS: &str = include_css!("banner.css");

fn install_banner_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(BANNER_SHEET, BANNER_CSS);
    }
}

/// Renders a calm, zero-shadow inline status banner with a semantic `3px` left accent bar.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn InlineBanner(
    #[prop(into, default = Signal::stored_local(BannerTone::Info))] tone: Signal<
        BannerTone,
        LocalStorage,
    >,
    #[prop(into, optional)] icon: Option<Signal<IconName, LocalStorage>>,
    #[prop(into, default = Signal::stored_local(false))] compact: Signal<bool, LocalStorage>,
    #[prop(default = false)] floating: bool,
    #[prop(into, optional)] summary: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] actions: Option<AnyView>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_banner_stylesheet();
    let resolved_icon = Signal::derive_local(move || {
        icon.map_or_else(|| tone.get().default_icon(), |sig| sig.get())
    });
    let a11y = A11yBinding::with_role(move || tone.get().role());
    let own = Attrs::new()
        .attribute(AttrName::new("data-tone"), move || {
            Some(tone.get().as_str().to_owned())
        })
        .attribute(AttrName::new("data-compact"), move || {
            compact.get().then(|| "true".to_owned())
        })
        .attribute(
            AttrName::new("data-floating"),
            floating.then(|| "true".to_owned()),
        )
        .a11y_from(a11y);

    view! {
        row(class = "gds-inline-banner", {..own}, class = class, {..attrs}) {
            row(class = "gds-inline-banner__lead") {
                box(class = "gds-inline-banner__icon", a11y:hidden = true) {
                    Icon(name = resolved_icon)
                }
                column(class = "gds-inline-banner__body") {
                    {summary.map(|text_sig| view! {
                        text(class = "gds-inline-banner__summary") {{move || text_sig.get()}}
                    }.into_view())}
                    {children.map(Children::into_view_once)}
                }
            }
            {actions.map(|view| view! {
                row(class = "gds-inline-banner__actions") { {view} }
            }.into_view())}
        }
    }
}
