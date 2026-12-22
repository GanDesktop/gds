//! Pure workspace menu action helpers (tab opening, clipboard path copy, volume/terminal/page actions).

use std::path::PathBuf;

use gds::i18n;
use zgui::prelude::*;

use super::super::terminals::TerminalDock;
use crate::{
    entities::{
        file::ui::FileIcon,
        location::{Location, scheme::TagAddress, volumes},
    },
    features::file_operations::{Batch, Error},
    pages::workspace::{
        navigation::Navigator,
        operations::{DeviceOps, Dispatch, Lifecycle, LocalOps},
        projection::{Rows, UiState},
        state::{
            context::Context,
            menus::{DirectoryAction, DirectoryTarget},
            model::{Pane, Prompt, Row},
        },
    },
};

pub(super) fn place_location(row: &Row) -> Option<Location> {
    match row {
        Row::Place(location) => Some(location.clone()),
        Row::File(entry) => Some(Location::from(entry.path.as_path())),
        Row::Tag(tag) => TagAddress::new(tag).ok().map(Location::Tags),
        _ => None,
    }
}

pub(super) fn open_selected_tab(ctx: &Context) {
    let devices = DeviceOps(ctx);
    let nav = Navigator(ctx);
    for row in ctx.read_untracked(|state| state.tab().selected()) {
        let location = match row {
            Row::File(entry) if FileIcon::is_directory(&entry) => {
                Location::from(entry.path.as_path())
            }
            Row::Place(location) => location,
            Row::Remote(entry) if entry.kind == gds::service::remote::EntryKind::Directory => {
                Location::Remote(entry.address)
            }
            Row::Archive(entry)
                if entry.meta.kind == gds::service::archive::EntryKind::Directory =>
            {
                Location::Archive(entry.address)
            }
            Row::Volume(volume) if !volume.mount_points.is_empty() => {
                devices.open_volume(&volume.id, true);
                continue;
            }
            _ => continue,
        };
        nav.new_tab(Some(location));
    }
}

pub(super) fn open_selected_with(ctx: &Context) {
    let paths = ctx.read_untracked(|state| {
        state
            .tab()
            .selected()
            .iter()
            .filter_map(|row| row.path().map(ToOwned::to_owned))
            .collect::<Vec<_>>()
    });
    let lifecycle = Lifecycle(ctx);
    for path in paths {
        lifecycle.open_file(path, gds::service::desktop::OpenMode::ChooseApplication);
    }
}

pub(in crate::pages::workspace) struct LocalRevealTarget {
    pub(in crate::pages::workspace) directory: PathBuf,
    pub(in crate::pages::workspace) selection: Vec<PathBuf>,
}

impl LocalRevealTarget {
    pub(in crate::pages::workspace) fn folders(directories: Vec<PathBuf>) -> Vec<Self> {
        let mut targets = Vec::<Self>::new();
        for directory in directories {
            if !targets.iter().any(|target| target.directory == directory) {
                targets.push(Self {
                    directory,
                    selection: Vec::new(),
                });
            }
        }
        targets
    }

    pub(in crate::pages::workspace) fn items(paths: Vec<PathBuf>) -> Vec<Self> {
        let mut targets = Vec::<Self>::new();
        for path in paths {
            let directory = path.parent().unwrap_or(&path).to_owned();
            if let Some(target) = targets
                .iter_mut()
                .find(|target| target.directory == directory)
            {
                if !target.selection.contains(&path) {
                    target.selection.push(path);
                }
            } else {
                targets.push(Self {
                    directory,
                    selection: vec![path],
                });
            }
        }
        targets
    }
}

pub(in crate::pages::workspace) fn selection_has_dotfile(paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| {
        path.file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
    })
}

pub(super) fn reveal_local_targets(ctx: &Context, targets: Vec<LocalRevealTarget>) {
    ctx.show_files();
    let nav = Navigator(ctx);
    let rows = Rows(ctx);
    for target in targets {
        let existing = ctx.read_untracked(|state| {
            state
                .tabs
                .iter()
                .position(|tab| tab.navigation.path() == Some(target.directory.as_path()))
        });
        if let Some(index) = existing {
            nav.select_tab(index);
        } else {
            nav.new_tab(Some(Location::from(target.directory.as_path())));
        }
        let reveal_dotfiles = selection_has_dotfile(&target.selection);
        ctx.update(|state| {
            let tab = state.tab_mut();
            tab.search = None;
            tab.navigation.view_mut().filter.clear();
            tab.reveal_hidden = reveal_dotfiles;
        });
        ctx.inputs().recursive_search.set(false);
        ctx.inputs().filter.set(String::new());
        nav.reveal_paths(target.selection);
        rows.sync_address();
        nav.refresh();
    }
    ctx.focus_content();
}

pub(super) fn show_selected_parent(ctx: &Context) {
    if ctx.read_untracked(|state| state.picker.is_some()) {
        return;
    }
    let paths = ctx.read_untracked(|state| {
        state
            .tab()
            .selected()
            .iter()
            .filter_map(|row| {
                match row {
                    Row::Place(location) => location.local_path(),
                    _ => row.path(),
                }
                .map(ToOwned::to_owned)
            })
            .collect::<Vec<_>>()
    });
    reveal_local_targets(ctx, LocalRevealTarget::items(paths));
}

fn write_clipboard_text(text: String) {
    if let Some(clipboard) = try_use_clipboard() {
        clipboard.set_text(ClipboardKind::Standard, text);
    }
}

fn copy_collection_uris(ctx: &Context, rows: &[Row]) {
    let result = rows
        .iter()
        .filter_map(place_location)
        .map(|location| location.uri())
        .collect::<Result<Vec<_>, _>>();
    match result {
        Ok(uris) if !uris.is_empty() => write_clipboard_text(uris.join("\n")),
        Ok(_) => {}
        Err(error) => ctx.report_notice(error.to_string()),
    }
}

pub(super) fn copy_selected_paths(ctx: &Context) {
    let (rows, collection) = ctx.read_untracked(|state| {
        let tab = state.tab();
        (
            tab.selected(),
            matches!(
                tab.navigation.location(),
                Location::Favorites | Location::Recent | Location::Tags(_)
            ),
        )
    });
    if collection {
        copy_collection_uris(ctx, &rows);
        return;
    }
    let paths = rows
        .iter()
        .filter_map(|row| row.path().map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    let text = if paths.is_empty() {
        rows.into_iter()
            .filter_map(|row| match row {
                Row::Remote(entry) => Some(Ok(entry.address.uri().to_owned())),
                Row::Archive(entry) => Some(Ok(entry.address.uri())),
                Row::Tag(_) => place_location(&row).map(|location| Ok(location.display_address())),
                Row::Place(location) => Some(match location.local_path() {
                    Some(path) => path.to_str().map(ToOwned::to_owned).ok_or_else(|| {
                        Error::NonUtf8Clipboard {
                            path: path.to_owned(),
                        }
                    }),
                    None => Ok(location.display_address()),
                }),
                _ => None,
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|addresses| addresses.join("\n"))
    } else {
        Batch::new(paths).and_then(|batch| batch.clipboard_text())
    };
    match text {
        Ok(text) if !text.is_empty() => write_clipboard_text(text),
        Ok(_) => {}
        Err(error) => ctx.report_notice(error.to_string()),
    }
}

pub(super) fn toggle_show_hidden(ctx: &Context) {
    ctx.edit_preferences(|prefs| {
        prefs.files.show_hidden = !prefs.files.show_hidden;
    });
}

pub(super) fn change_volume(ctx: &Context, action: volumes::DeviceAction) {
    DeviceOps(ctx).request_device_action(action);
}

pub(super) fn show_help(ctx: &Context) {
    UiState(ctx).open_page(Pane::Help);
}

pub(super) fn show_about(ctx: &Context) {
    ctx.open_prompt(Prompt::About);
}

pub(super) fn open_external_terminal(ctx: &Context, path: PathBuf) {
    let scope = ctx.scope();
    ctx.work(
        "Open external terminal",
        async move {
            gds::service::desktop::Desktop::new(scope)
                .open_terminal(&path)
                .await
                .map_err(|error| error.to_string())
        },
        |ctx, result| {
            if let Err(error) = result {
                ctx.report_notice(error);
            }
        },
    );
}

pub(super) fn directory_action_available(
    ctx: &Context,
    action: DirectoryAction,
    target: &DirectoryTarget,
) -> bool {
    ctx.read_untracked(|state| target.matches_state(state))
        && match action {
            DirectoryAction::NewFolder | DirectoryAction::Paste => {
                !target.removal_in_progress(&ctx.services().volumes)
                    && !ctx.is_files_task_busy_untracked()
                    && !ctx.read_untracked(|state| state.tab().navigation.is_loading())
                    && (!matches!(action, DirectoryAction::Paste)
                        || ctx.services().clipboard.can_paste_untracked())
            }
            DirectoryAction::InternalTerminal => {
                !target.removal_in_progress(&ctx.services().volumes)
                    && ctx.services().preferences.snapshot().terminal_enabled()
                    && ctx.read_untracked(|state| state.picker.is_none())
            }
            DirectoryAction::Terminal => {
                !target.removal_in_progress(&ctx.services().volumes)
                    && ctx.services().preferences.snapshot().terminal_enabled()
            }
            DirectoryAction::Refresh => true,
        }
}

pub(super) fn run_directory_action(
    ctx: &Context,
    action: DirectoryAction,
    target: DirectoryTarget,
) {
    let Some(path) = ctx.read_untracked(|state| target.current_path(state)) else {
        ctx.report_notice(i18n::text_untracked("location-changed"));
        return;
    };
    if !directory_action_available(ctx, action, &target) {
        return;
    }
    match action {
        DirectoryAction::NewFolder => LocalOps(ctx).new_folder(),
        DirectoryAction::Paste => Dispatch(ctx).paste(),
        DirectoryAction::InternalTerminal => TerminalDock(ctx).new_terminal_at(path),
        DirectoryAction::Terminal => open_external_terminal(ctx, path),
        DirectoryAction::Refresh => Navigator(ctx).refresh(),
    }
}
