//! Count/dot/icon [`Badge`] overlays and semantic [`Tag`] pills modeled after GPUI Kit.

#[cfg(test)]
mod tests;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::vocab::{PointerButton, Role};
use zgui::{component, include_css, view};

use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

const BADGE_SHEET: &str = "gds-ui-badge";
const BADGE_CSS: &str = include_css!("badge.css");

fn install_badge_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(BADGE_SHEET, BADGE_CSS);
    }
}

/// Visual representation of a [`Badge`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BadgeVariant {
    #[default]
    Count,
    Dot,
    Icon(IconName),
}

/// Semantic color tone shared by [`Badge`] and [`Tag`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagTone {
    #[default]
    Default,
    Primary,
    Secondary,
    Success,
    Warning,
    Danger,
    Info,
}

impl TagTone {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Danger => "danger",
            Self::Info => "info",
        }
    }
}

/// Compactness tier for [`Badge`] and [`Tag`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagSize {
    Xs,
    #[default]
    Sm,
    Md,
}

impl TagSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xs => "xs",
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }

    #[must_use]
    pub const fn icon_px(self) -> f32 {
        match self {
            Self::Xs => 10.0,
            Self::Sm => 12.0,
            Self::Md => 13.0,
        }
    }
}

/// Formats a numeric badge count with GPUI Kit's `max` cap (`0` hides the badge; `> max` formats as `"{max}+"`).
#[must_use]
pub fn format_badge_count(count: usize, max: usize) -> Option<String> {
    if count == 0 {
        None
    } else if count > max {
        Some(format!("{max}+"))
    } else {
        Some(count.to_string())
    }
}

/// Count, dot, or icon badge that can either wrap a target element as a corner overlay or render inline.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Badge(
    #[prop(into, default = Signal::stored_local(0usize))] count: Signal<usize, LocalStorage>,
    #[prop(default = 99usize)] max: usize,
    #[prop(default = BadgeVariant::Count)] variant: BadgeVariant,
    #[prop(into, default = Signal::stored_local(TagTone::Primary))] tone: Signal<
        TagTone,
        LocalStorage,
    >,
    #[prop(default = TagSize::Sm)] size: TagSize,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_badge_stylesheet();
    let is_overlay = children.is_some();
    let size_str = match size {
        TagSize::Xs => "sm",
        TagSize::Sm => "md",
        TagSize::Md => "lg",
    };
    let kind_str = match variant {
        BadgeVariant::Count => "count",
        BadgeVariant::Dot => "dot",
        BadgeVariant::Icon(_) => "icon",
    };

    let render_indicator = move || {
        let visible = match variant {
            BadgeVariant::Count => count.get() > 0,
            BadgeVariant::Dot | BadgeVariant::Icon(_) => true,
        };
        if !visible {
            return AnyView::new(());
        }
        let body = match variant {
            BadgeVariant::Count => {
                let text = format_badge_count(count.get(), max).unwrap_or_default();
                AnyView::new(view! { text {{text}} })
            }
            BadgeVariant::Dot => AnyView::new(()),
            BadgeVariant::Icon(icon) => AnyView::new(view! {
                Icon(name = icon, size = size.icon_px())
            }),
        };
        AnyView::new(view! {
            box(
                class = "gds-badge",
                attr:data-overlay = is_overlay.then(|| "true".to_owned()),
                attr:data-kind = kind_str.to_owned(),
                attr:data-size = size_str.to_owned(),
                attr:data-tone = move || Some(tone.get().as_str().to_owned()),
            ) {
                {body}
            }
        })
    };

    if let Some(children) = children {
        AnyView::new(view! {
            box(class = "gds-badge-host", class = class, {..attrs}) {
                {children.into_view_once()}
                {render_indicator}
            }
        })
    } else {
        AnyView::new(view! {
            box(class = "gds-badge-inline", class = class, {..attrs}) {
                {render_indicator}
            }
        })
    }
}

/// Semantic status badge, chip, or removable tag pill modeled after GPUI Kit `Tag`.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Tag(
    #[prop(into, default = Signal::stored_local(TagTone::Default))] tone: Signal<
        TagTone,
        LocalStorage,
    >,
    #[prop(default = TagSize::Sm)] size: TagSize,
    #[prop(default = false)] outline: bool,
    #[prop(default = false)] pill: bool,
    #[prop(default = false)] tabular: bool,
    #[prop(into, default = Signal::stored_local(false))] selected: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(optional)] icon: Option<IconName>,
    #[prop(into, optional)] dot_color: Option<Signal<Option<String>, LocalStorage>>,
    #[prop(into, optional)] closable: Option<Signal<bool, LocalStorage>>,
    #[prop(optional)] on_close: Option<UnsyncCallback<()>>,
    #[prop(into, optional)] close_label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_badge_stylesheet();
    let show_close = closable.unwrap_or_else(|| Signal::stored_local(on_close.is_some()));
    let icon_size = size.icon_px();
    let own = Attrs::new()
        .attribute(AttrName::new("data-tone"), move || {
            Some(tone.get().as_str().to_owned())
        })
        .attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()))
        .attribute(
            AttrName::new("data-outline"),
            outline.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-pill"), pill.then(|| "true".to_owned()))
        .attribute(
            AttrName::new("data-tabular"),
            tabular.then(|| "true".to_owned()),
        )
        .attribute(AttrName::new("data-selected"), move || {
            selected.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-disabled"), move || {
            disabled.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-closable"), move || {
            show_close.get().then(|| "true".to_owned())
        });

    let close_btn = (closable.is_some() || on_close.is_some()).then(|| {
        let label = close_label
            .unwrap_or_else(|| Signal::derive_local(|| i18n_text_or("tag-remove", "Remove")));
        AnyView::new(view! {
            {move || {
                show_close.get().then(|| {
                    AnyView::new(view! {
                        control(
                            class = "gds-tag__close",
                            tabindex = move || {
                                if disabled.get() {
                                    Focus::Programmatic
                                } else {
                                    Focus::Sequential
                                }
                            },
                            a11y:role = Role::Button,
                            a11y:label = move || label.get(),
                            a11y:disabled = move || disabled.get(),
                            attr:data-disabled = move || disabled.get().then(|| "true".to_owned()),
                            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                                if ev.button == Some(PointerButton::Primary) {
                                    ev.stop_propagation();
                                }
                            },
                            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                ev.stop_propagation();
                                if disabled.get_untracked() {
                                    return;
                                }
                                if let Some(cb) = on_close {
                                    cb.run(());
                                }
                            },
                        ) {
                            Icon(name = IconName::X, size = 10.0)
                        }
                    })
                })
            }}
        })
    });

    view! {
        row(class = "gds-tag", {..own}, class = class, {..attrs}) {
            {dot_color.map(|color_sig| {
                AnyView::new(view! {
                    {move || {
                        color_sig.get().map(|css| {
                            AnyView::new(view! {
                                box(
                                    class = "gds-tag__dot",
                                    style:background-color = css,
                                    a11y:hidden = true,
                                ) {}
                            })
                        })
                    }}
                })
            })}
            {icon.map(|name| {
                AnyView::new(view! { Icon(name = name, size = icon_size) })
            })}
            box(class = "gds-tag__label") {
                {children.into_view_once()}
            }
            {close_btn}
        }
    }
}
