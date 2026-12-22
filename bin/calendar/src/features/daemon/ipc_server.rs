//! Unix-domain socket JSON-RPC 2.0 server mounted inside the headless background daemon.
//!
//! Strictly isolated from `crate::features::workspace_state`.

use std::path::PathBuf;

use chrono::Utc;
use chrono_tz::Tz;
use gds::service::task_manager::Scope;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use crate::entities::{
    DataRpcContext, ERR_INTERNAL, ERR_METHOD_NOT_FOUND, IpcCall, IpcServer, RpcResponse,
    handle_data_rpc,
};

use super::DaemonCommand;

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_daemon_ipc_server(
    scope: &Scope,
    socket_path: PathBuf,
    vdir_root: PathBuf,
    accounts_path: Option<PathBuf>,
    reminder_state_path: PathBuf,
    display_tz: Tz,
    daemon_tx: mpsc::Sender<DaemonCommand>,
    sync_tx: Option<mpsc::UnboundedSender<()>>,
    shutdown_rx: oneshot::Receiver<()>,
) {
    let (rx_tx, rx_rx) = oneshot::channel::<mpsc::Receiver<IpcCall>>();
    drop(
        scope.spawn_cancellable_named("Daemon IPC socket listener", async move {
            let (server, rx) = match IpcServer::bind(socket_path).await {
                Ok(bound) => bound,
                Err(err) => {
                    tracing::warn!(%err, "failed to bind daemon IPC socket");
                    return;
                }
            };
            if rx_tx.send(rx).is_err() {
                return;
            }
            server.serve(shutdown_rx).await;
        }),
    );

    drop(
        scope.spawn_cancellable_named("Daemon IPC request dispatcher", async move {
            let Ok(mut rx) = rx_rx.await else {
                return;
            };
            while let Some(call) = rx.recv().await {
                let data_ctx = DataRpcContext {
                    vdir_root: &vdir_root,
                    accounts_path: accounts_path.as_deref(),
                    reminder_state_path: &reminder_state_path,
                    display_tz,
                    now: Utc::now(),
                };
                if let Some(resp) = handle_data_rpc(&call.request, &data_ctx) {
                    if call.request.method == "events.quick_add" && resp.error.is_none() {
                        let _ = daemon_tx.try_send(DaemonCommand::ReloadDisk);
                    }
                    let _ = call.reply.send(resp);
                    continue;
                }

                let id = call.request.id;
                let response = match call.request.method.as_str() {
                    "sync.now" => {
                        let _ = daemon_tx.try_send(DaemonCommand::SyncNow);
                        if let Some(tx) = &sync_tx {
                            let _ = tx.send(());
                        }
                        RpcResponse::ok(id, json!({ "ok": true, "message": "sync scheduled" }))
                    }
                    "window.toggle" | "window.show" => {
                        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                        {
                            let token = call
                                .request
                                .params
                                .get("activation_token")
                                .and_then(serde_json::Value::as_str);
                            let _ =
                                crate::entities::try_delegate_to_running_instance(&[], None, token)
                                    .await;
                        }
                        RpcResponse::ok(id, json!({ "ok": true, "daemon_only": true }))
                    }
                    "window.hide" | "view.set" | "date.set" => RpcResponse::err(
                        id,
                        ERR_INTERNAL,
                        "daemon is running headless without a GUI window",
                    ),
                    other => RpcResponse::err(
                        id,
                        ERR_METHOD_NOT_FOUND,
                        format!("unknown IPC method {other:?}"),
                    ),
                };
                let _ = call.reply.send(response);
            }
        }),
    );
}
