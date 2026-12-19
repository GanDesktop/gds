//! Keyboard shortcut reference page for GDS Images, reusing shared `gds::ui::help` primitives.

use gds::i18n;
use gds::ui::Shortcut;
use gds::ui::help::{HelpPageProps, ShortcutHeadingProps, ShortcutRowProps, ShortcutSectionProps};
use zgui::prelude::*;
use zgui::{component, view};

struct ShortcutEntry {
    label_key: &'static str,
    shortcut: &'static str,
}

const SECTIONS: &[(&str, &[ShortcutEntry])] = &[
    (
        "help-application",
        &[
            ShortcutEntry {
                label_key: "action-open",
                shortcut: "Ctrl+O",
            },
            ShortcutEntry {
                label_key: "action-open-folder",
                shortcut: "Ctrl+Shift+O",
            },
            ShortcutEntry {
                label_key: "action-open-clipboard",
                shortcut: "Ctrl+Shift+V",
            },
            ShortcutEntry {
                label_key: "action-toggle-filmstrip",
                shortcut: "Ctrl+B",
            },
            ShortcutEntry {
                label_key: "action-toggle-inspector",
                shortcut: "Ctrl+P",
            },
            ShortcutEntry {
                label_key: "action-fullscreen",
                shortcut: "F11",
            },
            ShortcutEntry {
                label_key: "action-settings",
                shortcut: "Ctrl+,",
            },
            ShortcutEntry {
                label_key: "action-help",
                shortcut: "F1",
            },
            ShortcutEntry {
                label_key: "action-logs",
                shortcut: "Ctrl+Shift+L",
            },
            ShortcutEntry {
                label_key: "help-quit",
                shortcut: "Ctrl+Q",
            },
            ShortcutEntry {
                label_key: "help-cancel",
                shortcut: "Escape",
            },
        ],
    ),
    (
        "help-file",
        &[
            ShortcutEntry {
                label_key: "action-save",
                shortcut: "Ctrl+S",
            },
            ShortcutEntry {
                label_key: "action-save-as",
                shortcut: "Ctrl+Shift+S",
            },
            ShortcutEntry {
                label_key: "action-copy",
                shortcut: "Ctrl+C",
            },
            ShortcutEntry {
                label_key: "inspector-edit-metadata",
                shortcut: "Ctrl+I",
            },
            ShortcutEntry {
                label_key: "action-edit-location",
                shortcut: "Ctrl+L",
            },
            ShortcutEntry {
                label_key: "action-trash",
                shortcut: "Ctrl+Delete",
            },
        ],
    ),
    (
        "help-navigation",
        &[
            ShortcutEntry {
                label_key: "action-prev",
                shortcut: "Up",
            },
            ShortcutEntry {
                label_key: "action-next",
                shortcut: "Down",
            },
            ShortcutEntry {
                label_key: "help-first-image",
                shortcut: "Home",
            },
            ShortcutEntry {
                label_key: "help-last-image",
                shortcut: "End",
            },
            ShortcutEntry {
                label_key: "action-zoom-in",
                shortcut: "+",
            },
            ShortcutEntry {
                label_key: "action-zoom-out",
                shortcut: "-",
            },
            ShortcutEntry {
                label_key: "action-zoom-fit",
                shortcut: "F",
            },
            ShortcutEntry {
                label_key: "action-zoom-actual",
                shortcut: "Ctrl+1",
            },
        ],
    ),
    (
        "help-editing",
        &[
            ShortcutEntry {
                label_key: "action-undo",
                shortcut: "Ctrl+Z",
            },
            ShortcutEntry {
                label_key: "action-redo",
                shortcut: "Ctrl+Shift+Z",
            },
            ShortcutEntry {
                label_key: "action-rotate-cw",
                shortcut: "Ctrl+R",
            },
            ShortcutEntry {
                label_key: "action-rotate-ccw",
                shortcut: "Ctrl+Shift+R",
            },
            ShortcutEntry {
                label_key: "action-flip-h",
                shortcut: "Ctrl+M",
            },
            ShortcutEntry {
                label_key: "action-flip-v",
                shortcut: "Ctrl+Shift+M",
            },
            ShortcutEntry {
                label_key: "tool-apply-crop",
                shortcut: "Enter",
            },
        ],
    ),
    (
        "help-tools",
        &[
            ShortcutEntry {
                label_key: "tool-select",
                shortcut: "V",
            },
            ShortcutEntry {
                label_key: "tool-pan",
                shortcut: "H",
            },
            ShortcutEntry {
                label_key: "tool-eyedropper",
                shortcut: "E",
            },
            ShortcutEntry {
                label_key: "tool-crop",
                shortcut: "C",
            },
            ShortcutEntry {
                label_key: "tool-mosaic",
                shortcut: "M",
            },
            ShortcutEntry {
                label_key: "tool-blur",
                shortcut: "B",
            },
            ShortcutEntry {
                label_key: "tool-spotlight",
                shortcut: "S",
            },
            ShortcutEntry {
                label_key: "tool-arrow",
                shortcut: "A",
            },
            ShortcutEntry {
                label_key: "tool-rect",
                shortcut: "R",
            },
            ShortcutEntry {
                label_key: "tool-ellipse",
                shortcut: "O",
            },
            ShortcutEntry {
                label_key: "tool-line",
                shortcut: "L",
            },
            ShortcutEntry {
                label_key: "tool-brush",
                shortcut: "P",
            },
            ShortcutEntry {
                label_key: "tool-highlighter",
                shortcut: "K",
            },
            ShortcutEntry {
                label_key: "tool-text",
                shortcut: "T",
            },
            ShortcutEntry {
                label_key: "tool-number",
                shortcut: "N",
            },
        ],
    ),
    (
        "help-objects",
        &[
            ShortcutEntry {
                label_key: "help-select-all",
                shortcut: "Ctrl+A",
            },
            ShortcutEntry {
                label_key: "action-duplicate",
                shortcut: "Ctrl+D",
            },
            ShortcutEntry {
                label_key: "action-delete-object",
                shortcut: "Delete",
            },
            ShortcutEntry {
                label_key: "action-bring-forward",
                shortcut: "]",
            },
            ShortcutEntry {
                label_key: "action-send-backward",
                shortcut: "[",
            },
            ShortcutEntry {
                label_key: "action-bring-to-front",
                shortcut: "Ctrl+]",
            },
            ShortcutEntry {
                label_key: "action-send-to-back",
                shortcut: "Ctrl+[",
            },
        ],
    ),
    (
        "help-playback",
        &[
            ShortcutEntry {
                label_key: "action-play-pause",
                shortcut: "Space",
            },
            ShortcutEntry {
                label_key: "action-prev-frame",
                shortcut: ",",
            },
            ShortcutEntry {
                label_key: "action-next-frame",
                shortcut: ".",
            },
        ],
    ),
];

/// Renders the complete keyboard shortcut reference page for GDS Images.
#[component]
pub(crate) fn ImagesHelp() -> impl IntoView {
    let section_views = SECTIONS
        .iter()
        .map(|&(title_key, entries)| {
            let rows = entries
                .iter()
                .filter_map(|entry| {
                    if entry.label_key == "action-logs" && !gds::ui::logs::is_enabled() {
                        return None;
                    }
                    let label_key = entry.label_key;
                    let shortcut = Shortcut::parse(entry.shortcut)?;
                    Some(
                        view! {
                            ShortcutRow(
                                label = Signal::derive_local(move || i18n::text(label_key)),
                                shortcut = shortcut,
                            )
                        }
                        .into_view(),
                    )
                })
                .collect::<Vec<_>>();
            view! {
                ShortcutSection {
                    ShortcutHeading { {move || i18n::text(title_key)} }
                    {rows}
                }
            }
            .into_view()
        })
        .collect::<Vec<_>>();

    view! {
        HelpPage {
            {section_views}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_help_shortcut_entry_parses_cleanly() {
        for &(section, entries) in SECTIONS {
            assert!(!entries.is_empty(), "section {section} must not be empty");
            for entry in entries {
                assert!(
                    Shortcut::parse(entry.shortcut).is_some(),
                    "help entry {} has unparseable shortcut {:?}",
                    entry.label_key,
                    entry.shortcut
                );
            }
        }
    }
}
