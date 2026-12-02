//! Shared GDS tooltip wrappers around `zgui-ui::Tooltip` (`README.md` §1, `shortcuts.md` §3).

use unicode_segmentation::UnicodeSegmentation;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Memo};
use zgui::{component, css, view};
use zgui_ui::overlay::OverlayState;
use zgui_ui::{TooltipContentProps, TooltipProps, TooltipProviderProps, TooltipTriggerProps};

use crate::app::ui::register_transient_overlay;
pub use crate::appearance::tokens::TOOLTIP_DELAY;

const WORD_SEGMENT: usize = 16;

const SHEET: &str = css!(
    r#"
    .zui-tooltip,
    .zui-tooltip.gds-tooltip-content {
        --zui-surface-fill: var(--gds-panel);
        --zui-surface-ink: var(--gds-panel-foreground);
        --zui-surface-border: 1px solid var(--gds-border);
        --zui-surface-radius: 8px;
        background-color: var(--gds-panel);
        color: var(--gds-panel-foreground);
        border: 1px solid var(--gds-border);
        border-radius: 8px;
        padding: 6px 10px;
        max-width: 360px;
        max-height: 320px;
        overflow-y: auto;
        font-family: var(--gds-font-sans);
        font-size: var(--gds-text-sm, 14px);
        font-weight: 400;
        line-height: 1.35;
        box-shadow: var(--gds-elevation-tooltip);
    }

    .zui-tooltip .zui-tooltip__arrow {
        display: none;
    }

    .zui-tooltip .gds-tooltip-text,
    .gds-tooltip-text {
        color: var(--gds-panel-foreground);
        font-size: var(--gds-text-sm, 14px);
        line-height: 1.35;
        white-space: normal;
        overflow-wrap: anywhere;
    }

    .gds-tooltip-details {
        display: flex;
        flex-direction: column;
        gap: 4px;
        max-width: 340px;
        max-height: 304px;
        overflow-y: auto;
    }

    .gds-tooltip-details__title {
        color: var(--gds-panel-foreground);
        font-size: var(--gds-text-sm, 14px);
        font-weight: 600;
        line-height: 1.35;
        white-space: normal;
        overflow-wrap: anywhere;
    }

    .gds-tooltip-details__item {
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-muted-foreground);
        line-height: 1.35;
        white-space: normal;
        overflow-wrap: anywhere;
    }
    "#
);

/// Inserts zero-width break opportunities (`\u{200B}`) after path/token separators (`/`, `\`, `:`,
/// `-`, `_`) AND every 16 graphemes inside unbroken non-whitespace runs.
#[must_use]
pub fn wrap_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = 0usize;
    for grapheme in text.graphemes(true) {
        if grapheme.chars().all(char::is_whitespace) {
            run = 0;
            out.push_str(grapheme);
            continue;
        }
        if matches!(grapheme, "/" | "\\" | ":" | "-" | "_") {
            out.push_str(grapheme);
            out.push('\u{200B}');
            run = 0;
            continue;
        }
        if run == WORD_SEGMENT {
            out.push('\u{200B}');
            run = 0;
        }
        run += 1;
        out.push_str(grapheme);
    }
    out
}

pub(crate) fn install_tooltip_stylesheet() {
    if zgui::view::current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet("gds-ui-tooltip", SHEET);
    }
}

#[component]
pub(crate) fn TooltipTransientGuard() -> impl IntoView {
    if let Some(overlay) = OverlayState::current() {
        register_transient_overlay(overlay);
    }
}

/// Window-root tooltip configuration provider with GDS `400ms` hover delay.
#[component]
pub fn GdsTooltipProvider(children: Children) -> impl IntoView {
    install_tooltip_stylesheet();
    view! {
        TooltipProvider(delay = TOOLTIP_DELAY) {
            {children.into_view_once()}
        }
    }
}

/// Plain localized text content for a GDS tooltip bubble (`14px` `--gds-panel-foreground` with
/// CSS `overflow-wrap: anywhere` and clean AT-SPI text projection).
#[component]
pub fn TooltipText(#[prop(into)] text: Signal<String, LocalStorage>) -> impl IntoView {
    install_tooltip_stylesheet();
    view! {
        text(class = "gds-tooltip-text") {{move || text.get()}}
    }
}

/// Convenience helper pairing a trigger child with plain tooltip text using the `400ms` GDS hover
/// delay and immediate keyboard focus reveal.
#[component]
pub fn HintTooltip(
    #[prop(into)] text: Signal<String, LocalStorage>,
    #[prop(into, optional)] trigger_class: Classes,
    children: Children,
) -> impl IntoView {
    install_tooltip_stylesheet();
    view! {
        Tooltip(delay = TOOLTIP_DELAY) {
            TooltipTransientGuard()
            TooltipTrigger(class = trigger_class) {{children.into_view_once()}}
            TooltipContent(class = "gds-tooltip-content", arrow = false) {
                TooltipText(text = text)
            }
        }
    }
}

/// Tooltip wrapper pairing a semibold summary line with secondary muted detail lines.
#[component]
pub fn DetailsTooltip(
    #[prop(into)] summary: Signal<String, LocalStorage>,
    #[prop(into)] details: Signal<Vec<String>, LocalStorage>,
    children: Children,
) -> impl IntoView {
    install_tooltip_stylesheet();
    let detail_count = Memo::new(move |_| details.with(Vec::len));
    view! {
        Tooltip(delay = TOOLTIP_DELAY) {
            TooltipTransientGuard()
            TooltipTrigger {{children.into_view_once()}}
            TooltipContent(class = "gds-tooltip-content", arrow = false) {
                column(class = "gds-tooltip-details") {
                    text(class = "gds-tooltip-details__title") {{move || wrap_tokens(&summary.get())}}
                    for index in move || 0..detail_count.get(), key = |index: &usize| *index {
                        text(class = "gds-tooltip-details__item") {{move || {
                            details.with(|items| {
                                items
                                    .get(index)
                                    .map_or_else(String::new, |item| wrap_tokens(item))
                            })
                        }}}
                    }
                }
            }
        }
    }
}

/// Build plain tooltip body content matching legacy `tooltip::view(text)` callers.
#[must_use]
pub fn view(text: impl Into<String>) -> AnyView {
    let text = text.into();
    AnyView::new(view! { TooltipText(text = text) })
}

#[cfg(test)]
mod tests;
