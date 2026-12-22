//! Archive context-menu entries, empty-surface helpers, and page toolbar actions.

use std::path::{Path, PathBuf};

use gds::i18n;
use gds::service::archive::{ArchiveAddress, EntryKind};
use gds::ui::{
    IconName,
    menu::{MenuEntry, MenuIcon},
};
use zgui::prelude::*;
use zgui::reactive::UnsyncCallback;

use super::actions::{copy_selected_paths, open_selected_tab, toggle_show_hidden};
use super::pages::Action;
use crate::{
    entities::location::Location,
    pages::workspace::{
        navigation::Navigator,
        operations::{ArchiveOps, Dispatch, LocalOps},
        panes::Inspection,
        projection::Geometry,
        state::{
            context::Context,
            menus::Surface,
            model::{ArchiveRow, Contents, Row, State, archive_task_key},
        },
    },
    shared::ui::actions::Command,
};

fn item(
    ctx: &Context,
    label_id: &'static str,
    icon: IconName,
    shortcut: Option<Command>,
    disabled: bool,
    action: impl Fn(&Context) + 'static,
) -> MenuEntry {
    let weak = ctx.downgrade();
    MenuEntry::Item {
        label: i18n::text_untracked(label_id),
        icon: Some(MenuIcon::from(icon)),
        tooltip: None,
        shortcut: shortcut.map(Command::shortcut),
        disabled,
        destructive: false,
        on_select: UnsyncCallback::new(move |()| {
            if let Some(ctx) = weak.upgrade() {
                ctx.services().owner.with(|| action(&ctx));
            }
        }),
    }
}

/// Optional "Browse archive", "Browse archive in new tab", "Extract Here", and "Extract To…"
/// entries for a single local archive file.
pub(super) fn local_archive_browse_entries(
    ctx: &Context,
    path: &Path,
    disabled: bool,
) -> Vec<MenuEntry> {
    let open_path = path.to_path_buf();
    let tab_path = path.to_path_buf();
    let here_path = path.to_path_buf();
    let to_path = path.to_path_buf();
    let archive_busy =
        disabled || ctx.is_background_task_busy_untracked(&archive_task_key(active_tab_id(ctx)));
    vec![
        item(
            ctx,
            "archive-browse",
            IconName::FileArchive,
            None,
            disabled,
            move |c| Navigator(c).open(Location::Archive(ArchiveAddress::root(&open_path))),
        ),
        item(
            ctx,
            "archive-browse-new-tab",
            IconName::FolderPlus,
            None,
            disabled,
            move |c| Navigator(c).new_tab(Some(Location::Archive(ArchiveAddress::root(&tab_path)))),
        ),
        item(
            ctx,
            "archive-extract-here",
            IconName::ArchiveRestore,
            None,
            archive_busy,
            move |c| ArchiveOps(c).extract_here(here_path.clone()),
        ),
        item(
            ctx,
            "archive-extract-to",
            IconName::FolderDown,
            None,
            archive_busy,
            move |c| ArchiveOps(c).extract_to_picker(to_path.clone()),
        ),
    ]
}

/// Optional "Compress…" entry for any non-empty local file/folder selection.
pub(super) fn local_compress_entry(
    ctx: &Context,
    selected: &[Row],
    disabled: bool,
) -> Option<MenuEntry> {
    let paths: Vec<PathBuf> = selected
        .iter()
        .filter_map(|row| row.live_local_path().map(Path::to_path_buf))
        .collect();
    if paths.is_empty() {
        return None;
    }
    let archive_busy =
        disabled || ctx.is_background_task_busy_untracked(&archive_task_key(active_tab_id(ctx)));
    Some(item(
        ctx,
        "archive-compress",
        IconName::FileArchive,
        None,
        archive_busy,
        move |c| ArchiveOps(c).open_compress_dialog(paths.clone()),
    ))
}

fn active_tab_id(ctx: &Context) -> u64 {
    ctx.read_untracked(|state| state.tab().id)
}

/// Builds a [`Surface::ArchiveDirectory`] when the active tab holds a loaded archive listing.
pub(super) fn archive_directory_surface(state: &State, x: f32, y: f32) -> Option<Surface> {
    let tab = state.tab();
    match &tab.contents {
        Contents::Archive { address, .. } if !tab.navigation.is_loading() => {
            Some(Surface::ArchiveDirectory {
                tab: tab.id,
                address: address.clone(),
                x,
                y,
            })
        }
        _ => None,
    }
}

pub(super) fn archive_surface_matches(
    state: &State,
    tab_id: u64,
    target_address: &ArchiveAddress,
) -> bool {
    state.tab().id == tab_id
        && matches!(
            &state.tab().contents,
            Contents::Archive { address, .. } if address == target_address
        )
}

/// Background context menu when right-clicking empty space inside a virtual archive tab.
pub(super) fn archive_directory_entries(ctx: &Context) -> Vec<MenuEntry> {
    let (loaded, busy) = ctx.read_untracked(|state| {
        let tab = state.tab();
        (
            matches!(tab.contents, Contents::Archive { .. }),
            tab.navigation.is_loading()
                || ctx.is_background_task_busy_untracked(&archive_task_key(tab.id)),
        )
    });
    vec![
        item(
            ctx,
            "archive-extract-all",
            IconName::FolderDown,
            None,
            !loaded || busy,
            |c| ArchiveOps(c).extract_all_from_tab(),
        ),
        MenuEntry::Separator,
        item(
            ctx,
            Command::Refresh.label_id(),
            IconName::RefreshCw,
            Some(Command::Refresh),
            false,
            |c| Navigator(c).refresh(),
        ),
    ]
}

/// Selection context menu for rows inside a virtual archive tab.
pub(super) fn archive_selection_entries(ctx: &Context, row: &ArchiveRow) -> Vec<MenuEntry> {
    let (tab_id, selected, loading) = ctx.read_untracked(|state| {
        let tab = state.tab();
        (tab.id, tab.selected(), tab.navigation.is_loading())
    });
    let archive_busy = loading || ctx.is_background_task_busy_untracked(&archive_task_key(tab_id));
    let many = selected.len() > 1;
    let all_dirs = !selected.is_empty()
        && selected
            .iter()
            .all(|entry| matches!(entry, Row::Archive(a) if a.meta.kind == EntryKind::Directory));
    let mut entries = Vec::new();
    if !many {
        entries.push(item(
            ctx,
            Command::Open.label_id(),
            IconName::ExternalLink,
            Some(Command::Open),
            false,
            |c| Dispatch(c).open_selected(),
        ));
    }
    if row.meta.kind == EntryKind::Directory && all_dirs {
        entries.push(item(
            ctx,
            Command::OpenInNewTab.label_id(),
            IconName::Folder,
            Some(Command::OpenInNewTab),
            false,
            open_selected_tab,
        ));
    }
    if !entries.is_empty() {
        entries.push(MenuEntry::Separator);
    }
    entries.push(item(
        ctx,
        Command::Copy.label_id(),
        IconName::Copy,
        Some(Command::Copy),
        false,
        |c| LocalOps(c).copy(false),
    ));
    entries.push(item(
        ctx,
        "archive-extract-selected",
        IconName::ArchiveRestore,
        None,
        archive_busy || selected.is_empty(),
        |c| ArchiveOps(c).extract_selected_from_tab(),
    ));
    entries.push(item(
        ctx,
        "archive-extract-all",
        IconName::FolderDown,
        None,
        archive_busy,
        |c| ArchiveOps(c).extract_all_from_tab(),
    ));
    entries.push(item(
        ctx,
        "copy-path",
        IconName::ClipboardCopy,
        Some(Command::CopyPaths),
        false,
        copy_selected_paths,
    ));
    entries.push(MenuEntry::Separator);
    entries.push(item(
        ctx,
        Command::Refresh.label_id(),
        IconName::RefreshCw,
        Some(Command::Refresh),
        false,
        |c| Navigator(c).refresh(),
    ));
    entries
}

/// Page toolbar / overflow actions for a loaded archive tab.
pub(super) fn archive_page_actions(
    ctx: &Context,
    contents_loaded: bool,
    busy: bool,
    grid: bool,
) -> Vec<Action> {
    if !contents_loaded {
        return Vec::new();
    }
    let (tab_id, has_selection) = ctx.read(|state| {
        let tab = state.tab();
        (tab.id, !tab.navigation.view().selection.is_empty())
    });
    let archive_busy = busy || ctx.is_background_task_busy(&archive_task_key(tab_id));
    let show_hidden = ctx
        .services()
        .preferences
        .state()
        .with(|p| p.files.show_hidden);
    let details_permitted = Geometry(ctx).details_permitted();
    let details_visible = ctx.chrome().details.get();
    vec![
        Action::custom(
            "archive-extract-all",
            IconName::FolderDown,
            |c| ArchiveOps(c).extract_all_from_tab(),
            !archive_busy,
        ),
        Action::custom(
            "archive-extract-selected",
            IconName::ArchiveRestore,
            |c| ArchiveOps(c).extract_selected_from_tab(),
            !archive_busy && has_selection,
        ),
        Action::new(
            if grid { "view-list" } else { "view-grid" },
            if grid {
                IconName::List
            } else {
                IconName::LayoutGrid
            },
            Command::ViewMode,
            |c| Navigator(c).toggle_view(),
            !busy,
        ),
        Action::new(
            "show-hidden",
            IconName::Eye,
            Command::Hidden,
            toggle_show_hidden,
            !busy,
        )
        .checked(show_hidden),
        Action::new(
            "details-toggle",
            IconName::Info,
            Command::Details,
            |c| Inspection(c).toggle_details(),
            details_permitted,
        )
        .checked(details_visible && details_permitted),
        Action::new(
            "refresh",
            IconName::RefreshCw,
            Command::Refresh,
            |c| Navigator(c).refresh(),
            !busy,
        ),
    ]
}
