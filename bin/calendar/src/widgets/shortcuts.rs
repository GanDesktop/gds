//! Keyboard shortcuts reference subpage (`F1`) built on GDS `HelpPage` & `ShortcutRow`.

use gds::{
    i18n::text_untracked as text,
    ui::{
        Shortcut,
        help::{HelpPageProps, ShortcutHeadingProps, ShortcutRowProps, ShortcutSectionProps},
    },
};
use zgui::{component, prelude::*, view};

const SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "cal-sc-nav-heading",
        &[
            ("cal-sc-today", "T"),
            ("cal-sc-goto", "G"),
            ("cal-sc-prev", "Alt+Left"),
            ("cal-sc-next", "Alt+Right"),
            ("cal-sc-vim", "K"),
            ("cal-sc-month", "Ctrl+1"),
            ("cal-sc-week", "Ctrl+2"),
            ("cal-sc-day", "Ctrl+3"),
            ("cal-sc-agenda", "Ctrl+4"),
            ("cal-sc-year", "Ctrl+5"),
        ],
    ),
    (
        "cal-sc-events-heading",
        &[
            ("cal-sc-command-palette", "Ctrl+K"),
            ("cal-sc-quick-add", "/"),
            ("cal-sc-new-event", "Ctrl+N"),
            ("cal-sc-search", "Ctrl+F"),
            ("cal-sc-quick-peek", "Space"),
            ("cal-sc-edit", "F2"),
            ("cal-sc-duplicate", "Ctrl+D"),
            ("cal-sc-copy", "Ctrl+C"),
            ("cal-sc-paste", "Ctrl+V"),
            ("cal-sc-delete", "Delete"),
            ("cal-sc-import", "Ctrl+I"),
            ("cal-sc-export", "Ctrl+Shift+E"),
        ],
    ),
    (
        "cal-sc-workspace-heading",
        &[
            ("cal-sc-sidebar", "Ctrl+B"),
            ("cal-sc-inspector", "Ctrl+P"),
            ("cal-sc-tasks", "Ctrl+T"),
            ("cal-sc-sync", "Ctrl+R"),
            ("cal-sc-settings", "Ctrl+,"),
            ("cal-sc-shortcuts", "F1"),
        ],
    ),
];

#[component]
pub fn ShortcutsPage() -> impl IntoView {
    let sections: Vec<AnyView> = SECTIONS
        .iter()
        .map(|&(heading_key, rows)| {
            let mut items: Vec<AnyView> = rows
                .iter()
                .filter_map(|&(label_key, spec)| {
                    let shortcut = Shortcut::parse(spec)?;
                    Some(AnyView::new(view! {
                        ShortcutRow(
                            label = Signal::derive_local(move || text(label_key)),
                            shortcut = shortcut,
                        )
                    }))
                })
                .collect();
            if heading_key == "cal-sc-workspace-heading"
                && gds::ui::logs::is_enabled()
                && let Some(shortcut) = Shortcut::parse("Ctrl+Shift+L")
            {
                items.push(AnyView::new(view! {
                    ShortcutRow(
                        label = Signal::derive_local(|| text("logs-title")),
                        shortcut = shortcut,
                    )
                }));
            }
            AnyView::new(view! {
                ShortcutSection {
                    ShortcutHeading { {text(heading_key)} }
                    {items}
                }
            })
        })
        .collect();

    view! {
        HelpPage {
            {sections}
        }
    }
}
