//! Server mailbox names are opaque navigation targets. Only their labels are split for display.
use crate::entities::inbox::Folder;
use gds::ui::{
    IconName, IconProps, NavItemProps,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    disclosure::DisclosureIconProps,
    sidebar::SidebarPresentation,
};
use std::collections::{HashMap, HashSet};
use zgui::{prelude::*, reactive::UnsyncCallback};

#[derive(Clone, PartialEq, Eq, Hash)]
struct FolderRow {
    path: String,
    label: String,
    parents: Vec<String>,
    selectable: bool,
    branch: bool,
    icon: IconName,
}

fn catalog_rows(catalog: &[Folder], inbox: &str) -> Vec<FolderRow> {
    let mut known: HashMap<&str, Option<&Folder>> = catalog
        .iter()
        .map(|folder| {
            let path = if folder.name.eq_ignore_ascii_case("INBOX") {
                "INBOX"
            } else {
                folder.name.as_str()
            };
            (path, Some(folder))
        })
        .collect();
    known.entry("INBOX").or_insert(None);
    let mut branches = HashSet::new();
    let mut rows = Vec::with_capacity(known.len());
    for (&path, &folder) in &known {
        let delimiter = folder
            .and_then(|f| f.delimiter.as_deref())
            .filter(|d| !d.is_empty());
        let mut parents = Vec::new();
        let mut label = path;
        if let Some(delimiter) = delimiter {
            for (pos, _) in path.match_indices(delimiter) {
                let parent = &path[..pos];
                let parent = if parent.eq_ignore_ascii_case("INBOX") {
                    "INBOX"
                } else {
                    parent
                };
                if !parent.is_empty() && known.contains_key(parent) {
                    parents.push(parent.to_owned());
                    branches.insert(parent);
                    label = &path[pos + delimiter.len()..];
                }
            }
        }
        let icon = if path == "INBOX" {
            label = inbox;
            IconName::FolderDown
        } else {
            folder
                .and_then(|f| {
                    f.flags
                        .iter()
                        .find_map(|flag| match flag.to_ascii_lowercase().as_str() {
                            "\\sent" => Some(IconName::Send),
                            "\\archive" | "\\all" => Some(IconName::Archive),
                            "\\drafts" => Some(IconName::FilePen),
                            "\\junk" => Some(IconName::CircleAlert),
                            "\\trash" => Some(IconName::Trash),
                            "\\flagged" | "\\important" => Some(IconName::Star),
                            _ => None,
                        })
                })
                .unwrap_or(IconName::Folder)
        };
        rows.push(FolderRow {
            path: path.to_owned(),
            label: label.to_owned(),
            parents,
            selectable: folder.is_none_or(|f| f.selectable),
            branch: false,
            icon,
        });
    }
    for row in &mut rows {
        row.branch = branches.contains(row.path.as_str());
    }
    // A path sorts directly before its children, even when sibling names contain punctuation.
    rows.sort_by(|a, b| {
        let order = |row: &FolderRow| row.parents.first().unwrap_or(&row.path) != "INBOX";
        order(a).cmp(&order(b)).then_with(|| {
            a.parents
                .iter()
                .chain([&a.path])
                .cmp(b.parents.iter().chain([&b.path]))
        })
    });
    rows
}

#[component]
pub(crate) fn FolderNavigation(
    catalog: RwSignal<Vec<Folder>, LocalStorage>,
    active: Signal<Option<String>, LocalStorage>,
    folded: RwSignal<HashSet<String>, LocalStorage>,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    on_select: UnsyncCallback<String>,
) -> impl IntoView {
    let inbox = gds::i18n::text_untracked("mail-folder");
    view! {
        for row in move || catalog.with(|catalog| catalog_rows(catalog, &inbox)), key=|row:&FolderRow|row.clone() {
            {folder_item(row, active, folded, presentation, on_select)}
        }
    }
}

fn folder_item(
    row: FolderRow,
    active: Signal<Option<String>, LocalStorage>,
    folded: RwSignal<HashSet<String>, LocalStorage>,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    on_select: UnsyncCallback<String>,
) -> AnyView {
    let path = StoredValue::new_local(row.path);
    let depth = row.parents.len().min(5);
    let visible = Signal::derive_local(move || {
        let unfolded = folded.with(|set| !row.parents.iter().any(|parent| set.contains(parent)));
        if presentation.get().is_collapsed() {
            row.selectable && unfolded
        } else {
            unfolded
        }
    });
    let expanded =
        Signal::derive_local(move || !folded.with(|set| path.with_value(|p| set.contains(p))));
    let toggle = UnsyncCallback::new(move |_| {
        folded.update(|set| {
            path.with_value(|p| {
                if !set.remove(p) {
                    set.insert(p.clone());
                }
            })
        })
    });
    let accessible = if path.with_value(|p| p == "INBOX") {
        row.label.clone()
    } else {
        path.get_value()
    };
    let selected = Signal::derive_local(move || {
        active.with(|current| {
            current
                .as_ref()
                .is_some_and(|s| path.with_value(|p| s == p))
        })
    });
    let row_icon = if row.branch && !row.selectable {
        AnyView::new(view! { DisclosureIcon(expanded = expanded) })
    } else {
        AnyView::new(view! { Icon(name = row.icon, size = 18.) })
    };
    let branch_only = row.branch && !row.selectable;
    let disclosure = if branch_only {
        Attrs::new()
            .a11y_from(zgui::view::A11yBinding::new(Role::Button).expanded(move || expanded.get()))
    } else {
        Attrs::new()
    };
    let trailing = (row.branch && row.selectable).then(|| AnyView::new(view! {
        Button(
            variant = ButtonVariant::Ghost,
            size = ButtonSize::IconXs,
            tooltip = Signal::derive_local(move || {
                let folder = path.get_value();
                if expanded.get() { gds::t!("mail-fold-folder", folder) } else { gds::t!("mail-unfold-folder", folder) }
            }),
            a11y:label = move || {
                let folder = path.get_value();
                if expanded.get() { gds::t!("mail-fold-folder", folder) } else { gds::t!("mail-unfold-folder", folder) }
            },
            a11y:expanded = move || expanded.get(),
            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                ev.stop_propagation();
                toggle.run(());
            },
        ) {
            DisclosureIcon(expanded = expanded)
        }
    }));
    AnyView::new(view! {
        column(class="mail-folder-nav-row", class:mail-hidden=move || !visible.get(),
            a11y:hidden=move || !visible.get(),
            style:padding-left=move || Some(format!("{:.1}px", presentation.get().interpolate((depth * 12) as f32,0.)))) {
            NavItem(
                icon=row_icon, label=AnyView::new(row.label), trailing=trailing, selected=selected,
                tooltip=accessible.clone(), a11y:label=accessible, {..disclosure},
                disabled=!row.selectable && !row.branch,
                on_click=UnsyncCallback::new(move |_| {
                    if branch_only { toggle.run(()); } else { on_select.run(path.get_value()); }
                }),
            ) {}
        }
    })
}

#[cfg(test)]
mod tests;
