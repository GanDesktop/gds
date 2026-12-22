//! Circular user/entity avatars and stacked avatar groups over `zgui_ui::Avatar`.

pub use zgui_ui::AvatarSize;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::current_host;
use zgui::{component, include_css, view};
use zgui_ui::{
    AvatarBadgeProps as ZuiAvatarBadgeProps, AvatarGroupCountProps as ZuiAvatarGroupCountProps,
    AvatarGroupProps as ZuiAvatarGroupProps, AvatarProps as ZuiAvatarProps, AvatarStyle,
};

const ZUI_AVATAR_SHEET: &str = "zui-avatar";
const AVATAR_SHEET: &str = "gds-ui-avatar";
const AVATAR_CSS: &str = include_css!("avatar.css");

fn install_avatar_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_AVATAR_SHEET, AvatarStyle::CSS);
        zgui::view::install_stylesheet(AVATAR_SHEET, AVATAR_CSS);
    }
}

/// Derives concise 1–2 character monogram initials for an avatar fallback label (supports Latin & CJK).
#[must_use]
pub fn initials_for_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "?".to_owned();
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() >= 2 {
        let mut out = String::new();
        if let Some(ch) = words[0].chars().next() {
            out.extend(ch.to_uppercase());
        }
        if let Some(ch) = words[words.len() - 1].chars().next() {
            out.extend(ch.to_uppercase());
        }
        return out;
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return "?".to_owned();
    };
    if !first.is_ascii() {
        return first.to_string();
    }
    let mut out: String = first.to_uppercase().collect();
    if let Some(second) = chars.next() {
        out.extend(second.to_uppercase());
    }
    out
}

/// Circular user/calendar avatar with image URL fallback to monogram initials or custom children.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Avatar(
    #[prop(into, default = Signal::stored_local(None))] src: Signal<Option<String>, LocalStorage>,
    #[prop(default = AvatarSize::Md)] size: AvatarSize,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] fallback: Option<String>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_avatar_stylesheet();
    let fallback_text = fallback
        .or_else(|| label.as_deref().map(initials_for_name))
        .unwrap_or_else(|| "?".to_owned());

    view! {
        ZuiAvatar(
            src = src,
            size = size,
            label = label,
            class = "gds-avatar",
            class = class,
            {..attrs}
        ) {
            {match children {
                Some(ch) => ch.into_view_once(),
                None => AnyView::new(view! { text(class = "gds-avatar__fallback") {{fallback_text}} }),
            }}
        }
    }
}

/// Corner presence/status badge pinned to an [`Avatar`].
#[component]
pub fn AvatarBadge(
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_avatar_stylesheet();
    view! {
        ZuiAvatarBadge(
            label = label,
            class = "gds-avatar__badge",
            class = class,
            {..attrs}
        ) {
            {children.map(Children::into_view_once)}
        }
    }
}

/// Horizontally overlapping stack of [`Avatar`] items and an optional [`AvatarGroupCount`] tail.
#[component]
pub fn AvatarGroup(
    #[prop(default = AvatarSize::Md)] size: AvatarSize,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_avatar_stylesheet();
    view! {
        ZuiAvatarGroup(
            size = size,
            class = "gds-avatar-group",
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

/// Trailing `+N` overflow counter chip inside an [`AvatarGroup`].
#[component]
pub fn AvatarGroupCount(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_avatar_stylesheet();
    view! {
        ZuiAvatarGroupCount(
            class = "gds-avatar-group__count",
            class = class,
            {..attrs}
        ) {
            {children.into_view_once()}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::initials_for_name;

    #[test]
    fn initials_extracts_latin_two_word_single_word_and_cjk() {
        assert_eq!(initials_for_name("Clara Lindqvist"), "CL");
        assert_eq!(initials_for_name("Atlas"), "AT");
        assert_eq!(initials_for_name("林晓明"), "林");
        assert_eq!(initials_for_name("  "), "?");
    }
}
