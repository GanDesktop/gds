//! CLI subcommand dispatch over Unix-domain socket IPC with direct offline fallback.

use std::path::Path;

use anyhow::{Context as _, bail};
use chrono::Utc;
use gds::app::ProcessResources;
use serde_json::{Value, json};

use crate::{
    entities::{
        AccountsRegistry, CredentialStore, DataRpcContext, IpcError, JSONRPC_VERSION, RpcRequest,
        TodoRepository, VdirRepository, default_reminder_state_path, default_socket_path,
        handle_data_rpc, ipc_call, sync_account_headless,
    },
    features::{
        daemon::sync_enabled_accounts_once,
        workspace_state::{default_vdir_root, load_preferences_from_disk, open_vdir},
    },
};

use super::cli::{Cli, Command};

/// Result of dispatching a CLI subcommand.
pub enum SubcommandOutcome {
    Handled,
    LaunchDaemon,
    LaunchGui,
}

pub fn run_subcommand(
    args: &Cli,
    cmd: &Command,
    process: &ProcessResources,
) -> anyhow::Result<SubcommandOutcome> {
    if matches!(cmd, Command::Daemon) {
        return Ok(SubcommandOutcome::LaunchDaemon);
    }

    let socket_path = args.socket.clone().unwrap_or_else(default_socket_path);
    match cmd {
        Command::Toggle => {
            let params = json!({ "activation_token": current_activation_token() });
            match call_ipc(&socket_path, "window.toggle", params, process) {
                Ok(val) => {
                    if let Some(vis) = val.get("visible").and_then(Value::as_bool) {
                        println!("{}", if vis { "shown" } else { "hidden" });
                    }
                    Ok(SubcommandOutcome::Handled)
                }
                Err(IpcError::NotRunning(_)) => Ok(SubcommandOutcome::LaunchGui),
                Err(err) => Err(err.into()),
            }
        }
        Command::Show => {
            let params = json!({ "activation_token": current_activation_token() });
            match call_ipc(&socket_path, "window.show", params, process) {
                Ok(_) => Ok(SubcommandOutcome::Handled),
                Err(IpcError::NotRunning(_)) => Ok(SubcommandOutcome::LaunchGui),
                Err(err) => Err(err.into()),
            }
        }
        Command::Hide => {
            call_ipc(&socket_path, "window.hide", json!({}), process)
                .map_err(anyhow::Error::from)?;
            Ok(SubcommandOutcome::Handled)
        }
        Command::View { view } => {
            call_ipc(&socket_path, "view.set", json!({ "view": view }), process)
                .map_err(anyhow::Error::from)?;
            Ok(SubcommandOutcome::Handled)
        }
        Command::Date { date } => {
            call_ipc(&socket_path, "date.set", json!({ "date": date }), process)
                .map_err(anyhow::Error::from)?;
            Ok(SubcommandOutcome::Handled)
        }
        Command::List {
            from,
            to,
            days,
            json: as_json,
        } => {
            let params = json!({
                "from": from,
                "to": to,
                "days": days,
            });
            let result = call_or_offline(&socket_path, "events.list", params, args, process)?;
            if *as_json {
                print_json(&result)?;
            } else {
                print_events(&result);
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::Next {
            limit,
            json: as_json,
        } => {
            let params = json!({ "limit": limit });
            let result = call_or_offline(&socket_path, "events.next", params, args, process)?;
            if *as_json {
                print_json(&result)?;
            } else {
                print_events(&result);
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::Reminders { json: as_json } => {
            let result = call_or_offline(&socket_path, "reminders.list", json!({}), args, process)?;
            if *as_json {
                print_json(&result)?;
            } else {
                print_reminders(&result);
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::QuickAdd {
            text,
            calendar,
            json: as_json,
        } => {
            let params = json!({
                "text": text.join(" "),
                "calendar": calendar,
            });
            let result = call_or_offline(&socket_path, "events.quick_add", params, args, process)?;
            if *as_json {
                print_json(&result)?;
            } else {
                let summary = result
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("(Untitled)");
                let cal = result
                    .get("calendar_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let start = result.get("start").and_then(Value::as_str).unwrap_or("");
                let uid = result.get("uid").and_then(Value::as_str).unwrap_or("");
                println!("Added \"{summary}\" ({cal}) at {start} [{uid}]");
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::Sync {
            account,
            json: as_json,
        } => {
            let params = json!({ "account": account });
            let result = match call_ipc(&socket_path, "sync.now", params, process) {
                Ok(val) => val,
                Err(IpcError::NotRunning(_)) => {
                    run_sync_offline(args, account.as_deref(), process)?
                }
                Err(err) => return Err(err.into()),
            };
            if *as_json {
                print_json(&result)?;
            } else {
                let msg = result
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("sync complete");
                println!("{msg}");
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::Accounts { json: as_json } => {
            let result = call_or_offline(&socket_path, "accounts.list", json!({}), args, process)?;
            if *as_json {
                print_json(&result)?;
            } else {
                print_accounts(&result);
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::Status { pretty } => {
            let result = call_or_offline(&socket_path, "status.get", json!({}), args, process)?;
            if *pretty {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!("{}", serde_json::to_string(&result)?);
            }
            Ok(SubcommandOutcome::Handled)
        }
        Command::Daemon => Ok(SubcommandOutcome::LaunchDaemon),
    }
}

fn call_ipc(
    socket_path: &Path,
    method: &str,
    params: Value,
    process: &ProcessResources,
) -> Result<Value, IpcError> {
    process
        .supervisor
        .block_on_named(
            "Calendar IPC Request",
            ipc_call(socket_path, method, params),
        )
        .map_err(|err| IpcError::Protocol(format!("task supervisor failed: {err}")))?
}

fn call_or_offline(
    socket_path: &Path,
    method: &str,
    params: Value,
    args: &Cli,
    process: &ProcessResources,
) -> anyhow::Result<Value> {
    if args.vdir.is_none() || args.socket.is_some() {
        match call_ipc(socket_path, method, params.clone(), process) {
            Ok(val) => return Ok(val),
            Err(IpcError::NotRunning(_)) => {}
            Err(err) => return Err(err.into()),
        }
    }

    let (prefs, _) = load_preferences_from_disk();
    let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);
    if args.demo_seed {
        let _ = open_vdir(vdir_root.clone(), true)?;
    }
    let accounts_path = AccountsRegistry::default_accounts_path();
    let reminder_state_path =
        default_reminder_state_path().unwrap_or_else(|| vdir_root.join(".reminders.json"));
    let ctx = DataRpcContext {
        vdir_root: &vdir_root,
        accounts_path: accounts_path.as_deref(),
        reminder_state_path: &reminder_state_path,
        display_tz: prefs.display_zone(),
        now: Utc::now(),
    };
    let req = RpcRequest {
        jsonrpc: JSONRPC_VERSION.to_owned(),
        id: json!(1),
        method: method.to_owned(),
        params,
    };
    let Some(resp) = handle_data_rpc(&req, &ctx) else {
        bail!("offline handler does not support method {method:?}");
    };
    if let Some(error) = resp.error {
        bail!("RPC error {}: {}", error.code, error.message);
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

fn run_sync_offline(
    args: &Cli,
    account_id: Option<&str>,
    process: &ProcessResources,
) -> anyhow::Result<Value> {
    let Some(acct_path) = AccountsRegistry::default_accounts_path() else {
        return Ok(json!({ "ok": true, "message": "no accounts registry path available" }));
    };
    let vdir_root = args.vdir.clone().unwrap_or_else(default_vdir_root);

    if let Some(target_id) = account_id {
        let registry = AccountsRegistry::load(&acct_path).context("Load accounts registry")?;
        let Some(account) = registry.find(target_id).cloned() else {
            bail!("account {target_id:?} not found");
        };
        let mut store = VdirRepository::new(vdir_root.clone())
            .load()
            .map(|loaded| loaded.store)
            .unwrap_or_default();
        let mut todos = TodoRepository::load_from_vdir(&vdir_root).unwrap_or_default();
        let creds = CredentialStore::system();
        let now = Utc::now();
        let summary = process
            .supervisor
            .block_on_named("CLI Account Sync", async move {
                sync_account_headless(&account, &vdir_root, &mut store, &mut todos, &creds, now)
                    .await
            })
            .context("Run offline account sync")?
            .map_err(|err| anyhow::anyhow!(err))?;
        return Ok(json!({ "ok": true, "message": summary }));
    }

    process
        .supervisor
        .block_on_named("CLI Sync All Accounts", async move {
            sync_enabled_accounts_once(&vdir_root, &acct_path).await;
        })
        .context("Run offline sync for enabled accounts")?;
    Ok(json!({ "ok": true, "message": "synced enabled accounts" }))
}

fn print_json(value: &Value) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_events(value: &Value) {
    let Some(events) = value.get("events").and_then(Value::as_array) else {
        return;
    };
    if events.is_empty() {
        println!("No events.");
        return;
    }
    for ev in events {
        let start = ev.get("start").and_then(Value::as_str).unwrap_or("");
        let cal = ev.get("calendar_id").and_then(Value::as_str).unwrap_or("");
        let summary = ev.get("summary").and_then(Value::as_str).unwrap_or("");
        let loc = ev.get("location").and_then(Value::as_str).unwrap_or("");
        if loc.is_empty() {
            println!("{start}\t[{cal}]\t{summary}");
        } else {
            println!("{start}\t[{cal}]\t{summary} @ {loc}");
        }
    }
}

fn print_reminders(value: &Value) {
    for section in ["due", "upcoming"] {
        let Some(items) = value.get(section).and_then(Value::as_array) else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        println!("{}", section.to_ascii_uppercase());
        for item in items {
            let fire_at = item.get("fire_at").and_then(Value::as_str).unwrap_or("");
            let summary = item.get("summary").and_then(Value::as_str).unwrap_or("");
            println!("  {fire_at}\t{summary}");
        }
    }
}

fn print_accounts(value: &Value) {
    let Some(accounts) = value.get("accounts").and_then(Value::as_array) else {
        return;
    };
    if accounts.is_empty() {
        println!("No configured accounts.");
        return;
    }
    for acct in accounts {
        let id = acct.get("id").and_then(Value::as_str).unwrap_or("");
        let name = acct
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let kind = acct.get("kind").and_then(Value::as_str).unwrap_or("");
        let enabled = acct
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let state = if enabled { "enabled" } else { "disabled" };
        println!("{id}\t{kind}\t{state}\t{name}");
    }
}

fn current_activation_token() -> Option<String> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        crate::entities::activation_token_from_env()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}
