//! Calm pulsing loading placeholders ([`Skeleton`] and [`SkeletonText`]) over `zgui_ui::Skeleton`.

use zgui::prelude::*;
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};
use zgui_ui::{SkeletonProps as ZuiSkeletonProps, SkeletonStyle};

use crate::app::Gds;

const ZUI_SKELETON_SHEET: &str = "zui-skeleton";
const SKELETON_SHEET: &str = "gds-ui-skeleton";
const SKELETON_CSS: &str = include_css!("skeleton.css");

fn install_skeleton_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_SKELETON_SHEET, SkeletonStyle::CSS);
        zgui::view::install_stylesheet(SKELETON_SHEET, SKELETON_CSS);
    }
}

/// Shape preset for [`Skeleton`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkeletonVariant {
    #[default]
    Rect,
    Text,
    Circle,
}

impl SkeletonVariant {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::Text => "text",
            Self::Circle => "circle",
        }
    }
}

/// Pulsing placeholder block respecting GDS surface tokens and reduced-motion preferences.
#[component]
pub fn Skeleton(
    #[prop(default = SkeletonVariant::Rect)] variant: SkeletonVariant,
    #[prop(into, optional)] width: Option<String>,
    #[prop(into, optional)] height: Option<String>,
    #[prop(default = true)] animate: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_skeleton_stylesheets();
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-variant"),
            Some(variant.as_str().to_owned()),
        )
        .attribute(AttrName::new("data-static"), move || {
            let reduced = Gds::try_current().is_some_and(|gds| gds.appearance().motion().reduced());
            (!animate || reduced).then(|| "true".to_owned())
        });

    view! {
        ZuiSkeleton(
            class = "gds-skeleton",
            style:width = width,
            style:height = height,
            {..own},
            class = class,
            {..attrs},
        )
    }
}

/// Computes natural line widths for a [`SkeletonText`] paragraph block.
#[must_use]
pub fn skeleton_line_widths(lines: usize, last_line_width: &str) -> Vec<String> {
    let count = lines.max(1);
    (0..count)
        .map(|idx| {
            if count > 1 && idx + 1 == count {
                last_line_width.to_owned()
            } else {
                "100%".to_owned()
            }
        })
        .collect()
}

/// Multi-line text placeholder stack with a shorter trailing line for natural paragraph rhythm.
#[component]
pub fn SkeletonText(
    #[prop(default = 3usize)] lines: usize,
    #[prop(into, default = "72%".to_owned())] last_line_width: String,
    #[prop(default = true)] animate: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_skeleton_stylesheets();
    let widths = skeleton_line_widths(lines, &last_line_width);
    let rows: Vec<AnyView> = widths
        .into_iter()
        .map(|w| {
            AnyView::new(view! {
                Skeleton(variant = SkeletonVariant::Text, width = w, animate = animate)
            })
        })
        .collect();

    view! {
        column(class = "gds-skeleton-text", class = class, {..attrs}) {
            {rows}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::skeleton_line_widths;

    #[test]
    fn skeleton_text_widths_shorten_trailing_line_only_for_multiline() {
        assert_eq!(skeleton_line_widths(0, "65%"), vec!["100%"]);
        assert_eq!(skeleton_line_widths(1, "65%"), vec!["100%"]);
        assert_eq!(skeleton_line_widths(3, "68%"), vec!["100%", "100%", "68%"]);
    }
}
