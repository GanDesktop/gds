use zgui::prelude::*;
use zgui::{component, include_css, view};

use super::Shortcut;
use super::keycap::{KeycapProps, install_keycap_stylesheet};

const SHEET: &str = include_css!("badge.css");

fn install_badge_stylesheets() {
    if zgui::view::current_host().is_some() {
        zgui::view::install_stylesheet("gds-ui-shortcut-badge", SHEET);
        install_keycap_stylesheet();
    }
}

/// Declarative keycap cluster displaying a [`Shortcut`] or explicit gesture tokens.
#[component]
pub fn ShortcutBadge(
    #[prop(optional)] shortcut: Option<Shortcut>,
    #[prop(optional)] gesture: Option<Vec<String>>,
    #[prop(into, optional)] class: Classes,
) -> impl IntoView {
    install_badge_stylesheets();
    let tokens = match (gesture, shortcut) {
        (Some(keys), _) => keys,
        (None, Some(key)) => key.display_tokens(),
        (None, None) => Vec::new(),
    };
    view! {
        row(class = "gds-shortcut-badge", class = class) {
            for entry in move || tokens.clone().into_iter().enumerate().collect::<Vec<_>>(), key = |entry: &(usize, String)| entry.0 {
                Keycap(label = entry.1)
            }
        }
    }
}
