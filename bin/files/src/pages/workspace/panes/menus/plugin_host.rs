//! `Send + Sync` [`PluginHost`] bridge forwarding JS plugin API calls to the Files UI thread.

use std::{
    cell::RefCell,
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gds::{
    i18n,
    service::{
        desktop::{Desktop, LateFailureHandler, OpenContext, OpenMode},
        file_tags,
        plugins_js::{
            ConfirmRequest, HostFuture, NotifyLevel, PluginHost, PromptRequest, TerminalRequest,
        },
        task_manager::Scope,
        terminal::CommandLaunch,
    },
    t_untracked,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use zgui::{
    prelude::{ClipboardKind, try_use_clipboard},
    reactive::spawn_local,
};

use super::{
    super::terminals::TerminalDock,
    actions::{LocalRevealTarget, reveal_local_targets},
};
use crate::{
    entities::location::{Location, scheme},
    pages::workspace::{
        navigation::Navigator,
        operations::Lifecycle,
        state::{context::Context, model::ConfirmOptions},
    },
    shared::lib::clipboard,
};

enum HostCommand {
    Notify {
        message: String,
        level: NotifyLevel,
        desktop: bool,
    },
    Confirm {
        request: ConfirmRequest,
        cancel: CancellationToken,
        reply: oneshot::Sender<bool>,
    },
    Prompt {
        request: PromptRequest,
        cancel: CancellationToken,
        reply: oneshot::Sender<Option<String>>,
    },
    OpenTerminal {
        request: TerminalRequest,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetTaskLabel(String),
    SetTaskDetail(Option<String>),
    Refresh {
        include_trash: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Navigate {
        location: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    OpenTab {
        location: String,
        activate: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SelectPaths {
        paths: Vec<PathBuf>,
        reveal_hidden: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    OpenFile {
        path: PathBuf,
        choose_app: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    ReadClipboardText {
        reply: oneshot::Sender<Result<Option<String>, String>>,
    },
    WriteClipboardText {
        text: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    WriteClipboardFiles {
        paths: Vec<PathBuf>,
        cut: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    ReportLateFailure(String),
}

/// Workspace-backed [`PluginHost`] instance owned by one executing JS plugin action.
pub(super) struct WorkspacePluginHost {
    scope: Scope,
    tx: mpsc::UnboundedSender<HostCommand>,
}

impl WorkspacePluginHost {
    /// Creates a new `Send + Sync` host bridge and spawns its UI-thread command pump under
    /// `ctx.services().owner`. The pump exits automatically once the host handle is dropped.
    pub(super) fn new(ctx: &Context, task_key: String, action_label: String) -> Arc<Self> {
        let scope = ctx.scope();
        let (tx, mut rx) = mpsc::unbounded_channel::<HostCommand>();
        let weak = ctx.downgrade();

        ctx.services().owner.with(|| {
            drop(spawn_local(async move {
                while let Some(cmd) = rx.recv().await {
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    handle_command(&ctx, &task_key, &action_label, cmd);
                }
            }));
        });

        Arc::new(Self { scope, tx })
    }
}

fn handle_command(ctx: &Context, task_key: &str, action_label: &str, cmd: HostCommand) {
    match cmd {
        HostCommand::Notify {
            message,
            level,
            desktop,
        } => {
            match level {
                NotifyLevel::Info => ctx.report_info(message.clone()),
                NotifyLevel::Success => ctx.report_success(message.clone()),
                NotifyLevel::Warning => ctx.report_warning(message.clone()),
                NotifyLevel::Error => ctx.report_notice(message.clone()),
            }
            if desktop {
                let urgent = matches!(level, NotifyLevel::Warning | NotifyLevel::Error);
                ctx.notify_if_unfocused(
                    task_key.to_owned(),
                    action_label.to_owned(),
                    message,
                    urgent,
                );
            }
        }
        HostCommand::Confirm {
            request,
            cancel,
            reply,
        } => {
            if cancel.is_cancelled() {
                let _ = reply.send(false);
                return;
            }
            let reply_cell = Rc::new(RefCell::new(Some(reply)));
            let accept_cell = Rc::clone(&reply_cell);
            let cancel_cell = Rc::clone(&reply_cell);
            let primary = request
                .confirm_label
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| i18n::text_untracked("plugins-js-confirm-ok"));
            let options = ConfirmOptions {
                destructive: request.destructive,
                ..ConfirmOptions::default()
            };
            let prompt_id = ctx.confirm_cancellable(
                request.title,
                request.message,
                primary,
                options,
                move || {
                    if let Some(tx) = accept_cell.borrow_mut().take() {
                        let _ = tx.send(true);
                    }
                },
                move || {
                    if let Some(tx) = cancel_cell.borrow_mut().take() {
                        let _ = tx.send(false);
                    }
                },
            );
            watch_prompt_cancel(ctx, prompt_id, cancel);
        }
        HostCommand::Prompt {
            request,
            cancel,
            reply,
        } => {
            if cancel.is_cancelled() {
                let _ = reply.send(None);
                return;
            }
            let reply_cell = Rc::new(RefCell::new(Some(reply)));
            let submit_cell = Rc::clone(&reply_cell);
            let cancel_cell = Rc::clone(&reply_cell);
            let confirm_label = request
                .confirm_label
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| i18n::text_untracked("plugins-js-confirm-ok"));
            let prompt_id = ctx.plugin_input_prompt(
                request.title,
                request.message,
                request.default_value.unwrap_or_default(),
                request.placeholder,
                confirm_label,
                request.password,
                move |value| {
                    if let Some(tx) = submit_cell.borrow_mut().take() {
                        let _ = tx.send(Some(value));
                    }
                },
                move || {
                    if let Some(tx) = cancel_cell.borrow_mut().take() {
                        let _ = tx.send(None);
                    }
                },
            );
            watch_prompt_cancel(ctx, prompt_id, cancel);
        }
        HostCommand::OpenTerminal { request, reply } => {
            if !ctx.services().preferences.snapshot().terminal_enabled() {
                let _ = reply.send(Err(i18n::text_untracked("custom-action-terminal-disabled")));
                return;
            }
            let Some((program, args)) = request.argv.split_first() else {
                let _ = reply.send(Err("terminal command argv cannot be empty".to_owned()));
                return;
            };
            TerminalDock(ctx).run_command_at(
                request.title,
                request.cwd,
                CommandLaunch {
                    program: program.clone(),
                    args: args.to_vec(),
                    env: request.env,
                },
                request.close_on_exit,
            );
            let _ = reply.send(Ok(()));
        }
        HostCommand::SetTaskLabel(label) => {
            ctx.set_background_task_label(task_key, label);
        }
        HostCommand::SetTaskDetail(detail) => {
            ctx.set_background_task_detail(task_key, detail);
        }
        HostCommand::Refresh {
            include_trash,
            reply,
        } => {
            let nav = Navigator(ctx);
            nav.refresh();
            if include_trash {
                nav.refresh_location(&Location::Trash);
            }
            let _ = reply.send(Ok(()));
        }
        HostCommand::Navigate { location, reply } => match parse_plugin_location(&location) {
            Ok(loc) => {
                Navigator(ctx).open(loc);
                let _ = reply.send(Ok(()));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        HostCommand::OpenTab {
            location,
            activate,
            reply,
        } => match parse_plugin_location(&location) {
            Ok(loc) => {
                let prev_active =
                    (!activate).then(|| ctx.read_untracked(|state| state.tabs.active_index()));
                let nav = Navigator(ctx);
                nav.new_tab(Some(loc));
                if let Some(prev) = prev_active {
                    nav.select_tab(prev);
                }
                let _ = reply.send(Ok(()));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        HostCommand::SelectPaths {
            paths,
            reveal_hidden,
            reply,
        } => {
            if paths.is_empty() {
                let _ = reply.send(Ok(()));
                return;
            }
            let targets = LocalRevealTarget::items(paths);
            reveal_local_targets(ctx, targets);
            if reveal_hidden {
                ctx.update(|state| {
                    state.tab_mut().reveal_hidden = true;
                });
                Navigator(ctx).refresh();
            }
            let _ = reply.send(Ok(()));
        }
        HostCommand::OpenFile {
            path,
            choose_app,
            reply,
        } => {
            let mode = if choose_app {
                OpenMode::ChooseApplication
            } else {
                OpenMode::DefaultApplication
            };
            Lifecycle(ctx).open_file(path, mode);
            let _ = reply.send(Ok(()));
        }
        HostCommand::ReadClipboardText { reply } => {
            let Some(clip) = try_use_clipboard() else {
                let _ = reply.send(Ok(None));
                return;
            };
            let reply_cell = Rc::new(RefCell::new(Some(reply)));
            clip.read_text(ClipboardKind::Standard, move |maybe_text| {
                if let Some(tx) = reply_cell.borrow_mut().take() {
                    let _ = tx.send(Ok(maybe_text));
                }
            });
        }
        HostCommand::WriteClipboardText { text, reply } => {
            if let Some(clip) = try_use_clipboard() {
                clip.set_text(ClipboardKind::Standard, text);
            }
            let _ = reply.send(Ok(()));
        }
        HostCommand::WriteClipboardFiles { paths, cut, reply } => {
            let clip = ctx.services().clipboard.clone();
            let mode = if cut {
                clipboard::Mode::Cut
            } else {
                clipboard::Mode::Copy
            };
            ctx.services().owner.with(|| {
                drop(spawn_local(async move {
                    let res = clip
                        .write(mode, paths)
                        .await
                        .map(|_| ())
                        .map_err(|err| err.to_string());
                    let _ = reply.send(res);
                }));
            });
        }
        HostCommand::ReportLateFailure(detail) => {
            let message = t_untracked!(
                "custom-action-failed-detail",
                name = action_label.to_owned(),
                detail = detail
            );
            ctx.report_notice(message.clone());
            ctx.notify_if_unfocused(task_key.to_owned(), action_label.to_owned(), message, true);
        }
    }
}

fn watch_prompt_cancel(ctx: &Context, prompt_id: u64, cancel: CancellationToken) {
    let weak = ctx.downgrade();
    ctx.services().owner.with(|| {
        drop(spawn_local(async move {
            cancel.cancelled().await;
            if let Some(ctx) = weak.upgrade() {
                let _ = ctx.cancel_settlement_prompt(prompt_id);
            }
        }));
    });
}

fn parse_plugin_location(raw: &str) -> Result<Location, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("location cannot be empty".to_owned());
    }
    if scheme::recognizes(trimmed) {
        return scheme::parse(trimmed).map_err(|err| err.to_string());
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Ok(Location::from(path));
    }
    Err(format!(
        "expected an absolute path or supported URI, got `{trimmed}`"
    ))
}

impl PluginHost for WorkspacePluginHost {
    fn scope(&self) -> Scope {
        self.scope.clone()
    }

    fn notify(&self, message: String, level: NotifyLevel, desktop: bool) {
        let _ = self.tx.send(HostCommand::Notify {
            message,
            level,
            desktop,
        });
    }

    fn confirm<'a>(
        &'a self,
        request: ConfirmRequest,
        cancel: CancellationToken,
    ) -> HostFuture<'a, bool> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            if self
                .tx
                .send(HostCommand::Confirm {
                    request,
                    cancel,
                    reply,
                })
                .is_err()
            {
                return false;
            }
            rx.await.unwrap_or(false)
        })
    }

    fn prompt<'a>(
        &'a self,
        request: PromptRequest,
        cancel: CancellationToken,
    ) -> HostFuture<'a, Option<String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            if self
                .tx
                .send(HostCommand::Prompt {
                    request,
                    cancel,
                    reply,
                })
                .is_err()
            {
                return None;
            }
            rx.await.unwrap_or(None)
        })
    }

    fn open_terminal<'a>(&'a self, request: TerminalRequest) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::OpenTerminal { request, reply })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn set_task_label(&self, label: String) {
        let _ = self.tx.send(HostCommand::SetTaskLabel(label));
    }

    fn set_task_detail(&self, detail: Option<String>) {
        let _ = self.tx.send(HostCommand::SetTaskDetail(detail));
    }

    fn refresh(&self) -> HostFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::Refresh {
                    include_trash: false,
                    reply,
                })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn navigate<'a>(&'a self, location: String) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::Navigate { location, reply })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn open_tab<'a>(
        &'a self,
        location: String,
        activate: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::OpenTab {
                    location,
                    activate,
                    reply,
                })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn select_paths<'a>(
        &'a self,
        paths: Vec<PathBuf>,
        reveal_hidden: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::SelectPaths {
                    paths,
                    reveal_hidden,
                    reply,
                })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn open_file<'a>(
        &'a self,
        path: PathBuf,
        choose_app: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::OpenFile {
                    path,
                    choose_app,
                    reply,
                })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn open_uri<'a>(&'a self, uri: String) -> HostFuture<'a, Result<(), String>> {
        let scope = self.scope.clone();
        Box::pin(async move {
            Desktop::new(scope)
                .open_uri_with_context(&uri, OpenContext::default())
                .await
                .map(|_| ())
                .map_err(|err| err.to_string())
        })
    }

    fn trash_paths<'a>(&'a self, paths: Vec<PathBuf>) -> HostFuture<'a, Result<(), String>> {
        let scope = self.scope.clone();
        let tx = self.tx.clone();
        Box::pin(async move {
            if paths.is_empty() {
                return Ok(());
            }
            let task = scope.spawn_blocking_named("Trash plugin paths", move || {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                {
                    for path in &paths {
                        trash::delete(path).map_err(|err| format!("{}: {err}", path.display()))?;
                    }
                    Ok::<(), String>(())
                }
                #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                {
                    let _ = paths;
                    Err::<(), String>("trash is only supported on Linux and FreeBSD".to_owned())
                }
            });
            task.await.map_err(|err| err.to_string())??;
            let (reply, rx) = oneshot::channel();
            let _ = tx.send(HostCommand::Refresh {
                include_trash: true,
                reply,
            });
            let _ = rx.await;
            Ok(())
        })
    }

    fn read_clipboard_text(&self) -> HostFuture<'_, Result<Option<String>, String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::ReadClipboardText { reply })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn write_clipboard_text<'a>(&'a self, text: String) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::WriteClipboardText { text, reply })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn write_clipboard_files<'a>(
        &'a self,
        paths: Vec<PathBuf>,
        cut: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            self.tx
                .send(HostCommand::WriteClipboardFiles { paths, cut, reply })
                .map_err(|_| "workspace closed".to_owned())?;
            rx.await.map_err(|_| "workspace closed".to_owned())?
        })
    }

    fn get_tags<'a>(&'a self, path: PathBuf) -> HostFuture<'a, Result<Vec<String>, String>> {
        let scope = self.scope.clone();
        Box::pin(async move {
            let task = scope.spawn_blocking_named("Read plugin file tags", move || {
                file_tags::read(&path).map_err(|err| err.to_string())
            });
            task.await.map_err(|err| err.to_string())?
        })
    }

    fn set_tags<'a>(
        &'a self,
        path: PathBuf,
        tags: Vec<String>,
    ) -> HostFuture<'a, Result<(), String>> {
        let scope = self.scope.clone();
        Box::pin(async move {
            let task = scope.spawn_blocking_named("Write plugin file tags", move || {
                file_tags::write(&path, &tags).map_err(|err| err.to_string())
            });
            task.await.map_err(|err| err.to_string())?
        })
    }

    fn spawn_detached<'a>(
        &'a self,
        argv: Vec<OsString>,
        cwd: PathBuf,
        env: Vec<(OsString, OsString)>,
        external_terminal: bool,
    ) -> HostFuture<'a, Result<(), String>> {
        let scope = self.scope.clone();
        let late_tx = self.tx.clone();
        let on_late_failure: LateFailureHandler = Arc::new(move |detail| {
            let _ = late_tx.send(HostCommand::ReportLateFailure(detail));
        });
        Box::pin(async move {
            Desktop::new(scope)
                .spawn_command_with_failure_handler(
                    &argv,
                    &cwd,
                    external_terminal,
                    &env,
                    None,
                    Some(on_late_failure),
                )
                .await
                .map_err(|err| err.to_string())
        })
    }
}
