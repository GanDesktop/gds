//! GUI-side Unix-domain socket JSON-RPC 2.0 server bridge on the UI thread.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

use chrono::Utc;
use chrono_tz::Tz;
use gds::app::Gds;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use zgui::prelude::*;

use crate::{
    entities::{
        AccountsRegistry, CredentialStore, DataRpcContext, ERR_INTERNAL, ERR_INVALID_PARAMS,
        ERR_METHOD_NOT_FOUND, IpcCall, IpcServer, RpcResponse, TodoRepository, VdirRepository,
        handle_data_rpc, sync_account_headless,
    },
    features::{
        daemon::{DaemonCommand, sync_enabled_accounts_once},
        workspace_state::{CalendarController, CalendarView},
    },
    shared::parse_date_input,
};

pub(super) struct GuiIpcContext {
    pub active_window: Rc<RefCell<Option<zgui::runtime::WindowHandle>>>,
    pub active_ctrl: Rc<RefCell<Option<CalendarController>>>,
    pub open_window: Rc<RefCell<Option<Rc<dyn Fn()>>>>,
    pub ipc_hiding: Rc<Cell<bool>>,
    pub daemon_tx: mpsc::Sender<DaemonCommand>,
    pub vdir_root: PathBuf,
    pub accounts_path: Option<PathBuf>,
    pub reminder_state_path: PathBuf,
    pub display_tz: Tz,
}

pub(super) fn start_gui_ipc_server(gds: &Gds, socket_path: PathBuf, ctx: GuiIpcContext) {
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    zgui::reactive::on_cleanup_local(move || {
        let _ = shutdown_tx.send(());
    });

    let (rx_tx, rx_rx) = oneshot::channel::<mpsc::Receiver<IpcCall>>();
    let ipc_scope = gds.tasks().owner_scope("Calendar IPC Server");
    let sync_scope = gds.tasks().owner_scope("Calendar IPC Background Sync");
    drop(
        ipc_scope.spawn_cancellable_named("Serve gds-calendar IPC socket", async move {
            let (server, rx) = match IpcServer::bind(socket_path).await {
                Ok(bound) => bound,
                Err(err) => {
                    tracing::warn!(%err, "failed to bind calendar IPC socket");
                    return;
                }
            };
            if rx_tx.send(rx).is_err() {
                return;
            }
            server.serve(shutdown_rx).await;
        }),
    );

    zgui::reactive::spawn_local(async move {
        let Ok(mut rx) = rx_rx.await else {
            return;
        };
        while let Some(call) = rx.recv().await {
            let response = dispatch_gui_call(&call, &ctx, &sync_scope);
            let _ = call.reply.send(response);
        }
    });
}

fn dispatch_gui_call(
    call: &IpcCall,
    ctx: &GuiIpcContext,
    sync_scope: &gds::service::task_manager::Scope,
) -> RpcResponse {
    let display_tz = ctx
        .active_ctrl
        .borrow()
        .map_or(ctx.display_tz, |ctrl| ctrl.prefs.snapshot().display_zone());
    let data_ctx = DataRpcContext {
        vdir_root: &ctx.vdir_root,
        accounts_path: ctx.accounts_path.as_deref(),
        reminder_state_path: &ctx.reminder_state_path,
        display_tz,
        now: Utc::now(),
    };
    if let Some(resp) = handle_data_rpc(&call.request, &data_ctx) {
        if call.request.method == "events.quick_add" && resp.error.is_none() {
            if let Some(ctrl) = *ctx.active_ctrl.borrow() {
                ctrl.reload_from_vdir();
            }
            let _ = ctx.daemon_tx.try_send(DaemonCommand::ReloadDisk);
        }
        return resp;
    }

    let id = call.request.id.clone();
    match call.request.method.as_str() {
        "window.toggle" => {
            if let Some(win) = ctx.active_window.borrow().clone() {
                ctx.ipc_hiding.set(true);
                win.close();
                RpcResponse::ok(id, json!({ "visible": false }))
            } else {
                open_if_available(ctx);
                RpcResponse::ok(id, json!({ "visible": true }))
            }
        }
        "window.show" => {
            if let Some(win) = ctx.active_window.borrow().clone() {
                if let Some(token) = call
                    .request
                    .params
                    .get("activation_token")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                {
                    gds::ui::window::activate_with_token(&win, token);
                } else {
                    win.focus();
                }
            } else {
                open_if_available(ctx);
            }
            RpcResponse::ok(id, json!({ "ok": true }))
        }
        "window.hide" => {
            if let Some(win) = ctx.active_window.borrow().clone() {
                ctx.ipc_hiding.set(true);
                win.close();
            }
            RpcResponse::ok(id, json!({ "ok": true }))
        }
        "view.set" => {
            let Some(raw) = call.request.params.get("view").and_then(Value::as_str) else {
                return RpcResponse::err(id, ERR_INVALID_PARAMS, "view string is required");
            };
            let Some(view) = CalendarView::from_str_opt(raw) else {
                return RpcResponse::err(
                    id,
                    ERR_INVALID_PARAMS,
                    format!("unknown calendar view {raw:?}"),
                );
            };
            ensure_ctrl_open(ctx);
            if let Some(ctrl) = *ctx.active_ctrl.borrow() {
                ctrl.set_view(view);
                RpcResponse::ok(id, json!({ "ok": true, "view": view.as_str() }))
            } else {
                RpcResponse::err(id, ERR_INTERNAL, "no active calendar controller")
            }
        }
        "date.set" => {
            let Some(raw) = call.request.params.get("date").and_then(Value::as_str) else {
                return RpcResponse::err(id, ERR_INVALID_PARAMS, "date string is required");
            };
            let is_today = raw.trim().eq_ignore_ascii_case("today");
            let parsed_date = if is_today {
                None
            } else if let Some(date) = parse_date_input(raw) {
                Some(date)
            } else {
                return RpcResponse::err(
                    id,
                    ERR_INVALID_PARAMS,
                    format!("invalid date {raw:?}: expected YYYY-MM-DD or today"),
                );
            };
            ensure_ctrl_open(ctx);
            let Some(ctrl) = *ctx.active_ctrl.borrow() else {
                return RpcResponse::err(id, ERR_INTERNAL, "no active calendar controller");
            };
            let resolved = if let Some(date) = parsed_date {
                ctrl.select_date(date);
                date
            } else {
                ctrl.go_today();
                ctrl.anchor_date.get_untracked()
            };
            RpcResponse::ok(
                id,
                json!({ "ok": true, "date": resolved.format("%Y-%m-%d").to_string() }),
            )
        }
        "sync.now" => handle_sync_now(id, &call.request.params, ctx, sync_scope),
        other => RpcResponse::err(
            id,
            ERR_METHOD_NOT_FOUND,
            format!("unknown IPC method {other:?}"),
        ),
    }
}

fn handle_sync_now(
    id: Value,
    params: &Value,
    ctx: &GuiIpcContext,
    sync_scope: &gds::service::task_manager::Scope,
) -> RpcResponse {
    let account_id = params
        .get("account")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(ctrl) = *ctx.active_ctrl.borrow() {
        if let Some(target) = account_id.as_deref() {
            ctrl.sync_account(target);
        } else {
            ctrl.sync_all_accounts();
        }
        return RpcResponse::ok(id, json!({ "ok": true, "message": "sync started" }));
    }
    let Some(acct_path) = ctx.accounts_path.clone() else {
        return RpcResponse::ok(
            id,
            json!({ "ok": true, "message": "no accounts configured" }),
        );
    };
    let root = ctx.vdir_root.clone();
    let reload_tx = ctx.daemon_tx.clone();
    drop(sync_scope.spawn_cancellable_named("IPC background account sync", async move {
        if let Some(target_id) = account_id {
            if let Ok(registry) = AccountsRegistry::load(&acct_path)
                && let Some(account) = registry.find(&target_id)
            {
                let mut store = VdirRepository::new(root.clone())
                    .load()
                    .map(|loaded| loaded.store)
                    .unwrap_or_default();
                let mut todos = TodoRepository::load_from_vdir(&root).unwrap_or_default();
                let creds = CredentialStore::system();
                if let Err(err) =
                    sync_account_headless(account, &root, &mut store, &mut todos, &creds, Utc::now())
                        .await
                {
                    tracing::warn!(account = %target_id, %err, "IPC background account sync failed");
                }
            }
        } else {
            sync_enabled_accounts_once(&root, &acct_path).await;
        }
        let _ = reload_tx.send(DaemonCommand::ReloadDisk).await;
    }));
    RpcResponse::ok(id, json!({ "ok": true, "message": "sync scheduled" }))
}

fn open_if_available(ctx: &GuiIpcContext) {
    if let Some(opener) = ctx.open_window.borrow().clone() {
        opener();
    }
}

fn ensure_ctrl_open(ctx: &GuiIpcContext) {
    if ctx.active_ctrl.borrow().is_none() {
        open_if_available(ctx);
    }
}
