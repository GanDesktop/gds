//! Zero-I/O context-menu projection and multi-mode execution router for user-defined
//! TOML actions and drop-in `scripts/`.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gds::{
    app::Gds,
    i18n,
    service::{
        context_actions::{
            self, ActionSpec, BackgroundError, BackgroundNotify, Capabilities, Catalog,
            EntryKindFilter, ExecutionMode, IconSpec, MatchedMenu, MatchedNode, SelectionContext,
            TargetItem, TargetSurface, expand_action, match_catalog, run_background_command,
        },
        desktop::Desktop,
        remote::{self, Protocol},
        terminal::CommandLaunch,
    },
    t_untracked,
    ui::{
        IconName,
        menu::{MenuEntry, MenuIcon},
    },
};
use zgui::reactive::UnsyncCallback;

use super::super::terminals::TerminalDock;
use crate::{
    entities::{
        file::directory::{Entry, EntryKind, MimeGeneration},
        location::Location,
    },
    pages::workspace::state::{context::Context, menus::DirectoryTarget, model::Row},
};

struct OwnedTargetItem {
    path: Option<PathBuf>,
    uri: String,
    scheme: String,
    file_name: OsString,
    parent_dir: Option<PathBuf>,
    kind: EntryKindFilter,
    mime: String,
    capabilities: Capabilities,
}

struct OwnedSelectionContext {
    surface: TargetSurface,
    current_dir: Option<PathBuf>,
    current_dir_uri: Option<String>,
    current_dir_scheme: String,
    current_dir_capabilities: Capabilities,
    items: Vec<OwnedTargetItem>,
    locales: Vec<String>,
}

impl OwnedSelectionContext {
    fn borrow_items(&self) -> Vec<TargetItem<'_>> {
        self.items
            .iter()
            .map(|item| TargetItem {
                path: item.path.as_deref(),
                uri: &item.uri,
                scheme: &item.scheme,
                file_name: item.file_name.as_os_str(),
                parent_dir: item.parent_dir.as_deref(),
                kind: item.kind,
                mime: &item.mime,
                capabilities: item.capabilities,
            })
            .collect()
    }

    fn as_selection<'a>(&'a self, items: &'a [TargetItem<'a>]) -> SelectionContext<'a> {
        SelectionContext {
            surface: self.surface,
            current_dir: self.current_dir.as_deref(),
            current_dir_uri: self.current_dir_uri.as_deref(),
            current_dir_scheme: &self.current_dir_scheme,
            current_dir_capabilities: self.current_dir_capabilities,
            items,
            locales: &self.locales,
        }
    }
}

/// Build custom menu entries for local file/folder selections (regular directories and Recent).
pub(super) fn local_file_entries(
    ctx: &Context,
    selected: &[Row],
    fallback: &Entry,
    current_dir: Option<&Path>,
    disabled: bool,
) -> Vec<MenuEntry> {
    let catalog = ctx.services().context_actions.snapshot();
    if catalog.actions.is_empty() {
        return Vec::new();
    }

    let mime_gen = MimeGeneration::current();
    let mut entries: Vec<&Entry> = selected
        .iter()
        .filter_map(|row| match row {
            Row::File(file) => Some(file),
            _ => None,
        })
        .collect();
    if entries.is_empty() {
        entries.push(fallback);
    }

    let items = entries
        .into_iter()
        .map(|entry| local_target_item(entry, &mime_gen))
        .collect();

    let current_dir_buf = current_dir.map(Path::to_path_buf);
    let current_dir_uri = current_dir_buf.as_deref().map(path_uri);
    let owned = Arc::new(OwnedSelectionContext {
        surface: TargetSurface::Selection,
        current_dir: current_dir_buf,
        current_dir_uri,
        current_dir_scheme: "file".to_owned(),
        current_dir_capabilities: Capabilities {
            readable: true,
            writable: !disabled,
            executable: true,
            owner: false,
            local: true,
        },
        items,
        locales: active_locales(),
    });

    match_and_project(ctx, &catalog, &owned, &mime_gen, disabled)
}

/// Build custom menu entries for a local directory background right-click.
pub(super) fn directory_background_entries(
    ctx: &Context,
    target: &DirectoryTarget,
) -> Vec<MenuEntry> {
    let catalog = ctx.services().context_actions.snapshot();
    if catalog.actions.is_empty() {
        return Vec::new();
    }

    let Some(dir_path) = ctx.read_untracked(|state| target.current_path(state)) else {
        return Vec::new();
    };
    let unavailable = target.removal_in_progress(&ctx.services().volumes);
    let mime_gen = MimeGeneration::current();
    let dir_uri = path_uri(&dir_path);

    let owned = Arc::new(OwnedSelectionContext {
        surface: TargetSurface::Background,
        current_dir: Some(dir_path),
        current_dir_uri: Some(dir_uri),
        current_dir_scheme: "file".to_owned(),
        current_dir_capabilities: Capabilities {
            readable: true,
            writable: !unavailable,
            executable: true,
            owner: false,
            local: true,
        },
        items: Vec::new(),
        locales: active_locales(),
    });

    match_and_project(ctx, &catalog, &owned, &mime_gen, unavailable)
}

/// Build custom menu entries for remote SFTP/SMB selections.
///
/// Only actions that explicitly match the remote scheme (e.g. `schemes = ["sftp"]` or
/// `schemes = ["*"]`) are returned because actions default to `schemes = ["file"]`.
pub(super) fn remote_selection_entries(
    ctx: &Context,
    selected: &[Row],
    fallback: &remote::Entry,
) -> Vec<MenuEntry> {
    let catalog = ctx.services().context_actions.snapshot();
    if catalog.actions.is_empty() {
        return Vec::new();
    }

    let mime_gen = MimeGeneration::current();
    let mut entries: Vec<&remote::Entry> = selected
        .iter()
        .filter_map(|row| match row {
            Row::Remote(rem) => Some(rem),
            _ => None,
        })
        .collect();
    if entries.is_empty() {
        entries.push(fallback);
    }

    let items = entries
        .into_iter()
        .map(|entry| remote_target_item(entry, &mime_gen))
        .collect();

    let (current_dir_uri, current_dir_scheme) = ctx.read_untracked(|state| {
        if let Location::Remote(address) = state.tab().navigation.location() {
            (
                Some(address.uri().to_owned()),
                protocol_scheme(address.protocol()).to_owned(),
            )
        } else {
            (
                fallback.address.parent().map(|p| p.uri().to_owned()),
                protocol_scheme(fallback.address.protocol()).to_owned(),
            )
        }
    });

    let owned = Arc::new(OwnedSelectionContext {
        surface: TargetSurface::Selection,
        current_dir: None,
        current_dir_uri,
        current_dir_scheme,
        current_dir_capabilities: Capabilities::default(),
        items,
        locales: active_locales(),
    });

    match_and_project(ctx, &catalog, &owned, &mime_gen, false)
}

fn match_and_project(
    ctx: &Context,
    catalog: &Arc<Catalog>,
    owned: &Arc<OwnedSelectionContext>,
    mime_gen: &MimeGeneration,
    disabled: bool,
) -> Vec<MenuEntry> {
    let borrowed = owned.borrow_items();
    let selection = owned.as_selection(&borrowed);
    let mime_db = mime_gen.dataset();
    let matched = match_catalog(catalog, &selection, &mime_db);
    if matched.is_empty() {
        return Vec::new();
    }
    project_menu(ctx, catalog, owned, matched, disabled)
}

fn project_menu(
    ctx: &Context,
    catalog: &Arc<Catalog>,
    selection: &Arc<OwnedSelectionContext>,
    matched: MatchedMenu,
    disabled: bool,
) -> Vec<MenuEntry> {
    let mut out = Vec::new();
    for node in matched.top_level {
        out.push(project_node(ctx, catalog, selection, node, disabled));
    }
    if !matched.actions_submenu.is_empty() {
        let entries = matched
            .actions_submenu
            .into_iter()
            .map(|node| project_node(ctx, catalog, selection, node, disabled))
            .collect();
        out.push(MenuEntry::Submenu {
            label: i18n::text_untracked("custom-actions-menu"),
            icon: Some(MenuIcon::from(IconName::Zap)),
            entries,
        });
    }
    if !matched.scripts_submenu.is_empty() {
        let entries = matched
            .scripts_submenu
            .into_iter()
            .map(|node| project_node(ctx, catalog, selection, node, disabled))
            .collect();
        out.push(MenuEntry::Submenu {
            label: i18n::text_untracked("custom-scripts-menu"),
            icon: Some(MenuIcon::from(IconName::FileTerminal)),
            entries,
        });
    }
    out
}

fn project_node(
    ctx: &Context,
    catalog: &Arc<Catalog>,
    selection: &Arc<OwnedSelectionContext>,
    node: MatchedNode,
    disabled: bool,
) -> MenuEntry {
    match node {
        MatchedNode::Action {
            id,
            label,
            tooltip,
            icon,
            destructive,
            ..
        } => {
            let weak = ctx.downgrade();
            let catalog = Arc::clone(catalog);
            let selection = Arc::clone(selection);
            let display_label = label.clone();
            MenuEntry::Item {
                label,
                icon: icon.as_ref().and_then(map_icon),
                tooltip,
                shortcut: None,
                disabled,
                destructive,
                on_select: UnsyncCallback::new(move |()| {
                    if let Some(ctx) = weak.upgrade() {
                        ctx.services().owner.with(|| {
                            execute_action(&ctx, &catalog, &selection, &id, &display_label);
                        });
                    }
                }),
            }
        }
        MatchedNode::Submenu {
            label,
            icon,
            children,
            ..
        } => MenuEntry::Submenu {
            label,
            icon: icon.as_ref().and_then(map_icon),
            entries: children
                .into_iter()
                .map(|child| project_node(ctx, catalog, selection, child, disabled))
                .collect(),
        },
    }
}

fn map_icon(spec: &IconSpec) -> Option<MenuIcon> {
    match spec {
        IconSpec::Auto(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Some(icon) = IconName::from_name(&trimmed.to_ascii_lowercase()) {
                Some(MenuIcon::Builtin(icon))
            } else {
                Some(MenuIcon::Themed {
                    name: trimmed.to_owned().into(),
                    fallback: None,
                })
            }
        }
        IconSpec::Builtin(raw) => {
            IconName::from_name(&raw.trim().to_ascii_lowercase()).map(MenuIcon::Builtin)
        }
        IconSpec::Theme { name, fallback } => Some(MenuIcon::Themed {
            name: name.clone().into(),
            fallback: fallback
                .as_deref()
                .and_then(|name| IconName::from_name(&name.trim().to_ascii_lowercase())),
        }),
        IconSpec::Path { path, fallback } => Some(MenuIcon::Path {
            path: path.clone(),
            fallback: fallback
                .as_deref()
                .and_then(|name| IconName::from_name(&name.trim().to_ascii_lowercase())),
        }),
    }
}

fn active_locales() -> Vec<String> {
    let preferred = Gds::try_current().map(|app| app.i18n().language_untracked().locale());
    context_actions::resolve_locales(preferred)
}

fn path_uri(path: &Path) -> String {
    Location::from(path)
        .uri()
        .unwrap_or_else(|_| format!("file://{}", path.display()))
}

fn protocol_scheme(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Sftp => "sftp",
        Protocol::Smb => "smb",
    }
}

fn local_target_item(entry: &Entry, mime_gen: &MimeGeneration) -> OwnedTargetItem {
    let kind = match entry.kind {
        EntryKind::Directory => EntryKindFilter::Directory,
        EntryKind::File => EntryKindFilter::File,
        EntryKind::SymbolicLink => EntryKindFilter::Symlink,
        EntryKind::Other | EntryKind::Unknown => EntryKindFilter::Any,
    };
    let mime = if entry.is_directory_target() {
        "inode/directory".to_owned()
    } else if let Some(mime) = entry
        .details
        .display_content()
        .and_then(|content| content.mime.as_deref())
    {
        mime.to_owned()
    } else if let Some(mime) = mime_gen
        .detect_from_name(&entry.name)
        .and_then(|content| content.mime)
    {
        mime.to_string()
    } else {
        "application/octet-stream".to_owned()
    };

    OwnedTargetItem {
        path: Some(entry.path.clone()),
        uri: path_uri(&entry.path),
        scheme: "file".to_owned(),
        file_name: entry.name.clone(),
        parent_dir: entry.path.parent().map(Path::to_path_buf),
        kind,
        mime,
        capabilities: local_entry_capabilities(entry),
    }
}

fn local_entry_capabilities(entry: &Entry) -> Capabilities {
    let writable = entry.details.read_only.is_some_and(|ro| !ro);
    let owner = entry
        .details
        .owner
        .as_ref()
        .is_some_and(|owner| owner.is_current_user);
    let (readable, executable) = match (&entry.details.permissions, &entry.details.owner) {
        (Some(perms), Some(owner)) if owner.is_current_user => {
            (perms.owner.read, perms.owner.execute)
        }
        (Some(perms), _) => (
            perms.group.read || perms.other.read,
            perms.group.execute || perms.other.execute,
        ),
        (None, _) => (false, false),
    };
    Capabilities {
        readable,
        writable,
        executable,
        owner,
        local: true,
    }
}

fn remote_target_item(entry: &remote::Entry, mime_gen: &MimeGeneration) -> OwnedTargetItem {
    let kind = match entry.kind {
        remote::EntryKind::Directory => EntryKindFilter::Directory,
        remote::EntryKind::File => EntryKindFilter::File,
        remote::EntryKind::SymbolicLink => EntryKindFilter::Symlink,
        remote::EntryKind::Other => EntryKindFilter::Any,
    };
    let mime = if entry.kind == remote::EntryKind::Directory {
        "inode/directory".to_owned()
    } else if let Some(mime) = mime_gen
        .detect_from_name(OsStr::new(&entry.name))
        .and_then(|content| content.mime)
    {
        mime.to_string()
    } else {
        "application/octet-stream".to_owned()
    };

    OwnedTargetItem {
        path: None,
        uri: entry.address.uri().to_owned(),
        scheme: protocol_scheme(entry.address.protocol()).to_owned(),
        file_name: OsString::from(&entry.name),
        parent_dir: None,
        kind,
        mime,
        capabilities: Capabilities::default(),
    }
}

fn execute_action(
    ctx: &Context,
    catalog: &Catalog,
    owned: &OwnedSelectionContext,
    action_id: &str,
    label: &str,
) {
    let Some(action) = catalog
        .actions
        .iter()
        .find(|spec| spec.id == action_id)
        .cloned()
    else {
        return;
    };

    let home = ctx.read_untracked(|state| state.home.clone());
    let home_opt = home.is_absolute().then_some(home.as_path());
    let borrowed = owned.borrow_items();
    let selection = owned.as_selection(&borrowed);
    let batch = match expand_action(&action, &selection, home_opt) {
        Ok(batch) => batch,
        Err(error) => {
            ctx.report_notice(error.to_string());
            return;
        }
    };

    match action.run.mode {
        ExecutionMode::Detached | ExecutionMode::ExternalTerminal => {
            execute_detached(
                ctx,
                batch.commands,
                action.run.mode == ExecutionMode::ExternalTerminal,
            );
        }
        ExecutionMode::EmbeddedTerminal => {
            execute_embedded_terminal(ctx, &action, label, batch.commands);
        }
        ExecutionMode::Background => {
            execute_background(ctx, &action, label.to_owned(), batch.commands);
        }
    }
}

fn execute_detached(
    ctx: &Context,
    commands: Vec<context_actions::ExpandedCommand>,
    in_terminal: bool,
) {
    let scope = ctx.scope();
    ctx.work(
        "Run custom context action",
        async move {
            let desktop = Desktop::new(scope);
            for command in commands {
                let argv = command.full_argv();
                desktop
                    .spawn_command(&argv, &command.cwd, in_terminal, &command.env, None)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        },
        |ctx, result| {
            if let Err(error) = result {
                ctx.report_notice(error);
            }
        },
    );
}

fn execute_embedded_terminal(
    ctx: &Context,
    action: &ActionSpec,
    label: &str,
    commands: Vec<context_actions::ExpandedCommand>,
) {
    if !ctx.services().preferences.snapshot().terminal_enabled() {
        ctx.report_notice(i18n::text_untracked("custom-action-terminal-disabled"));
        return;
    }
    let total = commands.len();
    let dock = TerminalDock(ctx);
    for (idx, command) in commands.into_iter().enumerate() {
        let title = if total > 1 {
            format!("{label} ({}/{total})", idx + 1)
        } else {
            label.to_owned()
        };
        dock.run_command_at(
            title,
            command.cwd,
            CommandLaunch {
                program: command.program,
                args: command.args,
                env: command.env,
            },
            action.run.close_on_exit,
        );
    }
}

enum BackgroundBatchOutcome {
    Completed {
        detail: Option<String>,
    },
    Failed {
        exit_code: Option<i32>,
        detail: Option<String>,
    },
    Cancelled,
    TimedOut(Duration),
    SpawnFailed(String),
}

fn execute_background(
    ctx: &Context,
    action: &ActionSpec,
    label: String,
    commands: Vec<context_actions::ExpandedCommand>,
) {
    let seq = ctx.services().next_custom_action_id.get().wrapping_add(1);
    ctx.services().next_custom_action_id.set(seq);
    let task_key = format!("custom-action-{seq}");

    let Some(lease) = ctx.acquire_cancellable_task(task_key.clone(), label.clone()) else {
        return;
    };
    let cancel = lease.token();
    let (detail_tx, detail_rx) = tokio::sync::watch::channel::<Option<String>>(None);
    ctx.bind_task_progress(task_key.clone(), detail_rx, Clone::clone);

    let timeout = action.run.timeout;
    let notify = action.run.notify;
    let total = commands.len();

    ctx.work(
        "Run background context action",
        async move {
            let deadline = timeout.map(|dur| Instant::now() + dur);
            let mut last_detail: Option<String> = None;

            for (idx, command) in commands.into_iter().enumerate() {
                if total > 1 {
                    detail_tx.send_replace(Some(format!("{}/{total}", idx + 1)));
                }
                let remaining = match deadline {
                    Some(end) => {
                        let rem = end.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            return Ok(BackgroundBatchOutcome::TimedOut(
                                timeout.unwrap_or_default(),
                            ));
                        }
                        Some(rem)
                    }
                    None => None,
                };
                match run_background_command(&command, &cancel, remaining, &detail_tx).await {
                    Ok(outcome) if outcome.success() => {
                        if let Some(line) = outcome.summary_line() {
                            last_detail = Some(line);
                        }
                    }
                    Ok(outcome) => {
                        return Ok(BackgroundBatchOutcome::Failed {
                            exit_code: outcome.status.code(),
                            detail: outcome.summary_line(),
                        });
                    }
                    Err(BackgroundError::Cancelled) => {
                        return Ok(BackgroundBatchOutcome::Cancelled);
                    }
                    Err(BackgroundError::TimedOut(_)) => {
                        return Ok(BackgroundBatchOutcome::TimedOut(
                            timeout.unwrap_or_default(),
                        ));
                    }
                    Err(BackgroundError::Spawn(err) | BackgroundError::Io(err)) => {
                        return Ok(BackgroundBatchOutcome::SpawnFailed(err.to_string()));
                    }
                }
            }
            Ok(BackgroundBatchOutcome::Completed {
                detail: last_detail,
            })
        },
        move |ctx, result| {
            lease.finish();
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(error) => BackgroundBatchOutcome::SpawnFailed(error),
            };
            report_background_outcome(ctx, &task_key, &label, notify, outcome);
        },
    );
}

fn report_background_outcome(
    ctx: &Context,
    task_key: &str,
    label: &str,
    notify: BackgroundNotify,
    outcome: BackgroundBatchOutcome,
) {
    match outcome {
        BackgroundBatchOutcome::Completed { detail } => {
            if notify == BackgroundNotify::Always {
                let message = match detail {
                    Some(detail) => {
                        t_untracked!("custom-action-done-detail", name = label, detail = detail)
                    }
                    None => t_untracked!("custom-action-done", name = label),
                };
                ctx.report_success(message.clone());
                ctx.notify_if_unfocused(task_key.to_owned(), label.to_owned(), message, false);
            }
        }
        BackgroundBatchOutcome::Failed { exit_code, detail } => {
            if notify != BackgroundNotify::Never {
                let message = match (detail, exit_code) {
                    (Some(detail), _) => {
                        t_untracked!("custom-action-failed-detail", name = label, detail = detail)
                    }
                    (None, Some(code)) => t_untracked!(
                        "custom-action-failed-code",
                        name = label,
                        code = i64::from(code)
                    ),
                    (None, None) => t_untracked!("custom-action-failed", name = label),
                };
                ctx.report_notice(message.clone());
                ctx.notify_if_unfocused(task_key.to_owned(), label.to_owned(), message, true);
            }
        }
        BackgroundBatchOutcome::TimedOut(dur) => {
            if notify != BackgroundNotify::Never {
                let message = t_untracked!(
                    "custom-action-timed-out",
                    name = label,
                    seconds = dur.as_secs() as i64
                );
                ctx.report_notice(message.clone());
                ctx.notify_if_unfocused(task_key.to_owned(), label.to_owned(), message, true);
            }
        }
        BackgroundBatchOutcome::SpawnFailed(error) => {
            if notify != BackgroundNotify::Never {
                let message =
                    t_untracked!("custom-action-failed-detail", name = label, detail = error);
                ctx.report_notice(message.clone());
                ctx.notify_if_unfocused(task_key.to_owned(), label.to_owned(), message, true);
            }
        }
        BackgroundBatchOutcome::Cancelled => {
            if notify == BackgroundNotify::Always {
                ctx.report_info(t_untracked!("custom-action-cancelled", name = label));
            }
        }
    }
}

#[cfg(test)]
mod tests;
