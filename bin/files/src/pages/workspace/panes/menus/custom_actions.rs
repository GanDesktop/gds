//! Context-menu projection and execution for JavaScript plugins and drop-in `scripts/`.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use gds::{
    app::Gds,
    i18n,
    service::{
        context_actions::{
            self, BackgroundError, Capabilities, EntryKindFilter, IconSpec, ScriptCatalog,
            ScriptNode, SelectionContext, TargetItem, TargetSurface, build_script_command,
            run_background_command,
        },
        plugins_js::{
            PluginActionHandle, PluginContext, PluginTargetItem, ResolvedPluginMenu,
            ResolvedPluginNode, execute_plugin_action,
        },
        remote::{self, Protocol},
    },
    t_untracked,
    ui::{
        IconName,
        menu::{MenuEntry, MenuIcon},
    },
};
use zgui::reactive::{UnsyncCallback, spawn_local};

use super::plugin_host::WorkspacePluginHost;
use crate::{
    entities::{
        file::directory::{Entry, EntryKind, MimeGeneration},
        location::Location,
    },
    pages::workspace::state::{
        context::Context,
        menus::{DirectoryTarget, Surface},
        model::Row,
    },
};

struct OwnedTargetItem {
    path: Option<PathBuf>,
    uri: String,
    scheme: String,
    file_name: OsString,
    parent_dir: Option<PathBuf>,
    kind: EntryKindFilter,
    mime: String,
    size: Option<u64>,
    modified_ms: Option<i64>,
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

    fn to_plugin_context(&self, home_dir: Option<PathBuf>) -> PluginContext {
        let locale = active_locale_tag();
        PluginContext {
            surface: self.surface,
            current_dir: self.current_dir.clone(),
            current_dir_uri: self.current_dir_uri.clone(),
            current_dir_scheme: self.current_dir_scheme.clone(),
            current_dir_capabilities: self.current_dir_capabilities,
            home_dir,
            locale,
            locales: self.locales.clone(),
            items: self
                .items
                .iter()
                .map(|item| PluginTargetItem {
                    path: item.path.clone(),
                    uri: item.uri.clone(),
                    scheme: item.scheme.clone(),
                    file_name: item.file_name.clone(),
                    parent_dir: item.parent_dir.clone(),
                    kind: item.kind,
                    mime: item.mime.clone(),
                    size: item.size,
                    modified_ms: item.modified_ms,
                    capabilities: item.capabilities,
                })
                .collect(),
        }
    }
}

/// Start an asynchronous JS plugin probe (with configurable grace window and reactive patching)
/// when opening a selection or directory context menu outside picker mode.
pub(super) fn start_plugin_menu_probe(ctx: &Context, surface: &Surface) {
    if ctx.read_untracked(|state| state.picker.is_some()) {
        return;
    }
    let plugins_catalog = ctx.services().plugins_js.snapshot();
    if plugins_catalog.plugins.is_empty() {
        return;
    }
    let Some(owned) = owned_context_for_surface(ctx, surface) else {
        return;
    };
    let home = ctx.read_untracked(|state| state.home.clone());
    let home_dir = home.is_absolute().then_some(home);
    let plugin_ctx = owned.to_plugin_context(home_dir);
    let mime_db = MimeGeneration::current().dataset();
    if !plugins_catalog.needs_js_probe(&plugin_ctx, &mime_db) {
        return;
    }

    let catalog_revision = plugins_catalog.revision;
    let grace = ctx.services().plugins_js.config().grace_window;
    let hold_popup = !grace.is_zero();
    let (probe_id, cancel) = ctx.services().menus.plugin_probe.begin_probe(hold_popup);
    let scope = ctx.scope();
    let probe_scope = scope.clone();
    let probe_cancel = cancel.clone();
    let probe_task = scope.spawn_named("Probe JS context menu plugins", async move {
        plugins_catalog
            .probe_dynamic_menu(&plugin_ctx, mime_db, &probe_scope, probe_cancel)
            .await
    });

    let weak = ctx.downgrade();
    ctx.services().owner.with(|| {
        drop(spawn_local(async move {
            if !hold_popup {
                let Ok(menu) = probe_task.await else {
                    return;
                };
                if !cancel.is_cancelled()
                    && let Some(ctx) = weak.upgrade()
                {
                    report_probe_errors(&ctx, catalog_revision, &menu.errors);
                    ctx.services()
                        .menus
                        .plugin_probe
                        .commit_resolved(probe_id, menu);
                }
                return;
            }

            let mut probe_task = std::pin::pin!(probe_task);
            let sleep = tokio::time::sleep(grace);
            tokio::pin!(sleep);

            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                res = &mut probe_task => {
                    if !cancel.is_cancelled()
                        && let Some(ctx) = weak.upgrade()
                    {
                        let menu = res.unwrap_or_default();
                        report_probe_errors(&ctx, catalog_revision, &menu.errors);
                        ctx.services()
                            .menus
                            .plugin_probe
                            .commit_resolved(probe_id, menu);
                    }
                    return;
                }
                () = &mut sleep => {
                    if let Some(ctx) = weak.upgrade() {
                        ctx.services().menus.plugin_probe.finish_grace_window(probe_id);
                    } else {
                        return;
                    }
                }
            }

            // Grace window elapsed: static menu is now visible. Wait for the remaining probe
            // budget (bounded by `resolve_timeout`) and patch resolved dynamic items in place.
            let menu = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                res = &mut probe_task => match res {
                    Ok(menu) => menu,
                    Err(_) => return,
                },
            };
            if !cancel.is_cancelled()
                && let Some(ctx) = weak.upgrade()
                && ctx.services().menus.plugin_probe.is_current(probe_id)
            {
                report_probe_errors(&ctx, catalog_revision, &menu.errors);
                ctx.services()
                    .menus
                    .plugin_probe
                    .commit_resolved(probe_id, menu);
            }
        }));
    });
}

fn report_probe_errors(ctx: &Context, catalog_revision: u64, errors: &[String]) {
    let fresh = ctx
        .services()
        .menus
        .plugin_probe
        .take_new_probe_errors(catalog_revision, errors);
    let Some(first) = fresh.first() else {
        return;
    };
    let message = if fresh.len() == 1 {
        t_untracked!("plugins-js-runtime-warning", error = first.clone())
    } else {
        t_untracked!(
            "plugins-js-runtime-warnings",
            error = first.clone(),
            more = (fresh.len() - 1) as i64
        )
    };
    ctx.report_warning(message);
}

fn owned_context_for_surface(ctx: &Context, surface: &Surface) -> Option<OwnedSelectionContext> {
    let mime_gen = MimeGeneration::current();
    match surface {
        Surface::Directory { target, .. } => {
            let dir_path = ctx.read_untracked(|state| target.current_path(state))?;
            let unavailable = target.removal_in_progress(&ctx.services().volumes);
            Some(build_directory_context(dir_path, unavailable))
        }
        Surface::Selection { target, .. } => {
            let (row, selected, current_dir, location) = ctx.read_untracked(|state| {
                let tab = state.tab();
                (
                    target.resolve_row(state),
                    tab.selected(),
                    tab.navigation.path().map(ToOwned::to_owned),
                    tab.navigation.location().clone(),
                )
            });
            let row = row?;
            match &row {
                Row::File(entry) if !matches!(location, Location::Tags(_)) => {
                    let dir = if matches!(location, Location::Recent) {
                        None
                    } else {
                        current_dir.as_deref()
                    };
                    let unavailable = selected
                        .iter()
                        .filter_map(Row::path)
                        .any(|path| ctx.services().volumes.removal_in_progress(path));
                    Some(build_local_file_context(
                        &selected,
                        entry,
                        dir,
                        unavailable,
                        &mime_gen,
                    ))
                }
                Row::Remote(entry) => Some(build_remote_selection_context(
                    ctx, &selected, entry, &mime_gen,
                )),
                _ => None,
            }
        }
        _ => None,
    }
}

fn build_local_file_context(
    selected: &[Row],
    fallback: &Entry,
    current_dir: Option<&Path>,
    disabled: bool,
    mime_gen: &MimeGeneration,
) -> OwnedSelectionContext {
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
        .map(|entry| local_target_item(entry, mime_gen))
        .collect();
    let current_dir_buf = current_dir.map(Path::to_path_buf);
    let current_dir_uri = current_dir_buf.as_deref().map(path_uri);
    OwnedSelectionContext {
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
    }
}

fn build_directory_context(dir_path: PathBuf, unavailable: bool) -> OwnedSelectionContext {
    let dir_uri = path_uri(&dir_path);
    OwnedSelectionContext {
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
    }
}

fn build_remote_selection_context(
    ctx: &Context,
    selected: &[Row],
    fallback: &remote::Entry,
    mime_gen: &MimeGeneration,
) -> OwnedSelectionContext {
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
        .map(|entry| remote_target_item(entry, mime_gen))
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
    OwnedSelectionContext {
        surface: TargetSurface::Selection,
        current_dir: None,
        current_dir_uri,
        current_dir_scheme,
        current_dir_capabilities: Capabilities::default(),
        items,
        locales: active_locales(),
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
    let scripts = ctx.services().scripts.snapshot();
    let plugins = ctx.services().plugins_js.snapshot();
    if scripts.is_empty() && plugins.plugins.is_empty() {
        return Vec::new();
    }

    let mime_gen = MimeGeneration::current();
    let owned = Arc::new(build_local_file_context(
        selected,
        fallback,
        current_dir,
        disabled,
        &mime_gen,
    ));

    project_surface_entries(ctx, Some(&scripts), &owned, &mime_gen, disabled)
}

/// Build custom menu entries for a local directory background right-click.
pub(super) fn directory_background_entries(
    ctx: &Context,
    target: &DirectoryTarget,
) -> Vec<MenuEntry> {
    let scripts = ctx.services().scripts.snapshot();
    let plugins = ctx.services().plugins_js.snapshot();
    if scripts.is_empty() && plugins.plugins.is_empty() {
        return Vec::new();
    }

    let Some(dir_path) = ctx.read_untracked(|state| target.current_path(state)) else {
        return Vec::new();
    };
    let unavailable = target.removal_in_progress(&ctx.services().volumes);
    let mime_gen = MimeGeneration::current();
    let owned = Arc::new(build_directory_context(dir_path, unavailable));

    project_surface_entries(ctx, Some(&scripts), &owned, &mime_gen, unavailable)
}

/// Build custom menu entries for remote SFTP/SMB selections.
///
/// Only JS plugins that match the remote scheme (e.g. `schemes: ["sftp"]` or `schemes: ["*"]`)
/// are returned; drop-in `scripts/` are local-filesystem only.
pub(super) fn remote_selection_entries(
    ctx: &Context,
    selected: &[Row],
    fallback: &remote::Entry,
) -> Vec<MenuEntry> {
    let plugins = ctx.services().plugins_js.snapshot();
    if plugins.plugins.is_empty() {
        return Vec::new();
    }

    let mime_gen = MimeGeneration::current();
    let owned = Arc::new(build_remote_selection_context(
        ctx, selected, fallback, &mime_gen,
    ));

    project_surface_entries(ctx, None, &owned, &mime_gen, false)
}

fn project_surface_entries(
    ctx: &Context,
    scripts: Option<&Arc<ScriptCatalog>>,
    owned: &Arc<OwnedSelectionContext>,
    mime_gen: &MimeGeneration,
    disabled: bool,
) -> Vec<MenuEntry> {
    let mime_db = mime_gen.dataset();
    let plugins = ctx.services().plugins_js.snapshot();
    let (plugin_ctx, mut plugin_menu) = if plugins.plugins.is_empty() {
        (None, ResolvedPluginMenu::default())
    } else {
        let home = ctx.read_untracked(|state| state.home.clone());
        let home_dir = home.is_absolute().then_some(home);
        let pctx = owned.to_plugin_context(home_dir);
        let mut merged = plugins.collect_static_menu(&pctx, &mime_db);
        if let Some(dynamic) = ctx.services().menus.plugin_probe.current_resolved() {
            merged.merge(dynamic);
        }
        (Some(Arc::new(pctx)), merged)
    };
    if !plugin_menu.is_empty() {
        plugin_menu.sort_by_order();
    }

    let has_scripts = scripts.is_some_and(|catalog| !catalog.is_empty());
    if plugin_menu.is_empty() && !has_scripts {
        return Vec::new();
    }

    let mut out = Vec::new();
    if let Some(pctx) = plugin_ctx.as_ref() {
        for node in plugin_menu.top_level {
            out.push(project_plugin_node(ctx, pctx, node, disabled));
        }

        let actions_entries: Vec<MenuEntry> = plugin_menu
            .actions_submenu
            .into_iter()
            .map(|node| project_plugin_node(ctx, pctx, node, disabled))
            .collect();
        if !actions_entries.is_empty() {
            out.push(MenuEntry::Submenu {
                label: i18n::text_untracked("custom-actions-menu"),
                icon: Some(MenuIcon::from(IconName::Zap)),
                entries: actions_entries,
            });
        }
    }

    if let Some(scripts) = scripts.filter(|catalog| !catalog.is_empty()) {
        let entries = scripts
            .nodes
            .iter()
            .map(|node| project_script_node(ctx, owned, node, disabled))
            .collect();
        out.push(MenuEntry::Submenu {
            label: i18n::text_untracked("custom-scripts-menu"),
            icon: Some(MenuIcon::from(IconName::FileTerminal)),
            entries,
        });
    }

    out
}

fn project_plugin_node(
    ctx: &Context,
    plugin_ctx: &Arc<PluginContext>,
    node: ResolvedPluginNode,
    surface_disabled: bool,
) -> MenuEntry {
    match node {
        ResolvedPluginNode::Separator => MenuEntry::Separator,
        ResolvedPluginNode::Item {
            label,
            tooltip,
            icon,
            disabled,
            destructive,
            handle,
            ..
        } => {
            let weak = ctx.downgrade();
            let plugin_ctx = Arc::clone(plugin_ctx);
            let display_label = label.clone();
            MenuEntry::Item {
                label,
                icon: icon.as_ref().and_then(map_icon),
                tooltip,
                shortcut: None,
                disabled: surface_disabled || disabled,
                destructive,
                on_select: UnsyncCallback::new(move |()| {
                    if let Some(ctx) = weak.upgrade() {
                        let handle = handle.clone();
                        let pctx = (*plugin_ctx).clone();
                        let label = display_label.clone();
                        ctx.services().owner.with(|| {
                            execute_plugin_handle(&ctx, handle, pctx, label);
                        });
                    }
                }),
            }
        }
        ResolvedPluginNode::Submenu {
            label,
            icon,
            children,
            ..
        } => MenuEntry::Submenu {
            label,
            icon: icon.as_ref().and_then(map_icon),
            entries: children
                .into_iter()
                .map(|child| project_plugin_node(ctx, plugin_ctx, child, surface_disabled))
                .collect(),
        },
    }
}

fn project_script_node(
    ctx: &Context,
    selection: &Arc<OwnedSelectionContext>,
    node: &ScriptNode,
    disabled: bool,
) -> MenuEntry {
    match node {
        ScriptNode::Script { label, path } => {
            let weak = ctx.downgrade();
            let selection = Arc::clone(selection);
            let script_path = path.clone();
            let display_label = label.clone();
            MenuEntry::Item {
                label: label.clone(),
                icon: Some(MenuIcon::from(IconName::FileTerminal)),
                tooltip: None,
                shortcut: None,
                disabled,
                destructive: false,
                on_select: UnsyncCallback::new(move |()| {
                    if let Some(ctx) = weak.upgrade() {
                        let path = script_path.clone();
                        let label = display_label.clone();
                        let selection = Arc::clone(&selection);
                        ctx.services().owner.with(|| {
                            execute_script(&ctx, &path, label, &selection);
                        });
                    }
                }),
            }
        }
        ScriptNode::Folder { label, children } => MenuEntry::Submenu {
            label: label.clone(),
            icon: Some(MenuIcon::from(IconName::Folder)),
            entries: children
                .iter()
                .map(|child| project_script_node(ctx, selection, child, disabled))
                .collect(),
        },
    }
}

fn execute_plugin_handle(
    ctx: &Context,
    handle: PluginActionHandle,
    plugin_ctx: PluginContext,
    label: String,
) {
    let seq = ctx.services().next_custom_action_id.get().wrapping_add(1);
    ctx.services().next_custom_action_id.set(seq);
    let task_key = format!("custom-action-{seq}");

    let Some(lease) = ctx.acquire_cancellable_task(task_key.clone(), label.clone()) else {
        return;
    };
    let cancel = lease.token();
    let host = WorkspacePluginHost::new(ctx, task_key.clone(), label.clone());
    let mime_db = MimeGeneration::current().dataset();

    ctx.work(
        "Run JS plugin action",
        async move {
            let result = execute_plugin_action(handle, plugin_ctx, mime_db, host, cancel).await;
            Ok(result)
        },
        move |ctx, outer| {
            lease.finish();
            let err = match outer {
                Ok(Ok(())) => None,
                Ok(Err(msg)) => Some(msg),
                Err(msg) => Some(msg),
            };
            if let Some(detail) = err {
                let message = t_untracked!(
                    "custom-action-failed-detail",
                    name = label.clone(),
                    detail = detail
                );
                ctx.report_notice(message.clone());
                ctx.notify_if_unfocused(task_key, label, message, true);
            }
        },
    );
}

enum ScriptOutcome {
    Completed {
        detail: Option<String>,
    },
    Failed {
        exit_code: Option<i32>,
        detail: Option<String>,
    },
    Cancelled,
    SpawnFailed(String),
}

fn execute_script(ctx: &Context, script_path: &Path, label: String, owned: &OwnedSelectionContext) {
    let home = ctx.read_untracked(|state| state.home.clone());
    let home_opt = home.is_absolute().then_some(home.as_path());
    let borrowed = owned.borrow_items();
    let selection = owned.as_selection(&borrowed);
    let command = match build_script_command(script_path, &selection, home_opt) {
        Ok(command) => command,
        Err(error) => {
            ctx.report_notice(error.to_string());
            return;
        }
    };

    let seq = ctx.services().next_custom_action_id.get().wrapping_add(1);
    ctx.services().next_custom_action_id.set(seq);
    let task_key = format!("custom-action-{seq}");

    let Some(lease) = ctx.acquire_cancellable_task(task_key.clone(), label.clone()) else {
        return;
    };
    let cancel = lease.token();
    let (detail_tx, detail_rx) = tokio::sync::watch::channel::<Option<String>>(None);
    ctx.bind_task_progress(task_key.clone(), detail_rx, Clone::clone);

    ctx.work(
        "Run drop-in script",
        async move {
            let outcome = match run_background_command(&command, &cancel, None, &detail_tx).await {
                Ok(out) if out.success() => ScriptOutcome::Completed {
                    detail: out.summary_line(),
                },
                Ok(out) => ScriptOutcome::Failed {
                    exit_code: out.status.code(),
                    detail: out.summary_line(),
                },
                Err(BackgroundError::Cancelled) => ScriptOutcome::Cancelled,
                Err(error) => ScriptOutcome::SpawnFailed(error.to_string()),
            };
            Ok(outcome)
        },
        move |ctx, result| {
            lease.finish();
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(error) => ScriptOutcome::SpawnFailed(error),
            };
            report_script_outcome(ctx, &task_key, &label, outcome);
        },
    );
}

fn report_script_outcome(ctx: &Context, task_key: &str, label: &str, outcome: ScriptOutcome) {
    match outcome {
        ScriptOutcome::Completed { detail } => {
            let message = match detail {
                Some(detail) => {
                    t_untracked!("custom-action-done-detail", name = label, detail = detail)
                }
                None => t_untracked!("custom-action-done", name = label),
            };
            ctx.report_success(message.clone());
            ctx.notify_if_unfocused(task_key.to_owned(), label.to_owned(), message, false);
        }
        ScriptOutcome::Failed { exit_code, detail } => {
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
        ScriptOutcome::SpawnFailed(error) => {
            let message = t_untracked!("custom-action-failed-detail", name = label, detail = error);
            ctx.report_notice(message.clone());
            ctx.notify_if_unfocused(task_key.to_owned(), label.to_owned(), message, true);
        }
        ScriptOutcome::Cancelled => {
            ctx.report_info(t_untracked!("custom-action-cancelled", name = label));
        }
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

fn active_locale_tag() -> String {
    Gds::try_current()
        .map(|app| app.i18n().language_untracked().locale().to_owned())
        .unwrap_or_else(|| "en-US".to_owned())
}

fn active_locales() -> Vec<String> {
    let preferred = Gds::try_current().map(|app| app.i18n().language_untracked().locale());
    context_actions::resolve_locales(preferred)
}

fn system_time_ms(ts: SystemTime) -> Option<i64> {
    match ts.duration_since(UNIX_EPOCH) {
        Ok(dur) => i64::try_from(dur.as_millis()).ok(),
        Err(err) => i64::try_from(err.duration().as_millis()).ok().map(|ms| -ms),
    }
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
        size: entry.size,
        modified_ms: entry.modified.and_then(system_time_ms),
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
        size: entry.size,
        modified_ms: entry.modified.and_then(system_time_ms),
        capabilities: Capabilities::default(),
    }
}

#[cfg(test)]
mod tests;
