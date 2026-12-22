//! OAuth2 browser PKCE loopback flow and cloud provider (Google / Microsoft 365) sync helpers.

use std::path::Path;

use chrono::{Duration, Utc};
use tokio::sync::oneshot;

use super::AccountSyncOutcome;
use crate::entities::{
    AccountKind, AccountRecord, AccountSecret, AccountsRegistry, CalendarStore, CloudSyncState,
    CredentialStore, DateWindow, GoogleCalendarClient, LoopbackOAuthCallback, MicrosoftGraphClient,
    OAuthEndpoints, OAuthError, PkceChallenge, TodoItem, VdirRepository, ensure_fresh_access_token,
    exchange_code, item_label,
};
use crate::features::workspace_state::CalendarController;
use gds::{app::Gds, ui::notifications};
use zgui::prelude::*;

impl CalendarController {
    /// Cancels any active loopback OAuth2 browser sign-in listener.
    pub fn cancel_oauth_connect(self) {
        let _ = self.accounts.oauth_cancel.try_with_value(|cell| {
            if let Some(tx) = cell.borrow_mut().take() {
                let _ = tx.send(());
            }
        });
        self.accounts.oauth_busy.set(false);
    }

    /// Starts an interactive OAuth2 PKCE (`S256`) browser flow for Google or Microsoft 365,
    /// stores the resulting grant in the system keyring, saves `accounts.toml`, and syncs.
    pub fn connect_oauth_account(
        self,
        kind: AccountKind,
        display_name: String,
        username: String,
        client_id: String,
        client_secret: String,
        refresh_interval_min: u32,
    ) {
        if self.accounts.oauth_busy.get_untracked() {
            notifications::info("Another OAuth2 sign-in is already waiting for your browser");
            return;
        }
        let record = match kind {
            AccountKind::Google => {
                AccountRecord::new_google(display_name, username, &client_id, refresh_interval_min)
            }
            AccountKind::Microsoft => AccountRecord::new_microsoft(
                display_name,
                username,
                &client_id,
                refresh_interval_min,
            ),
            AccountKind::CalDav | AccountKind::Webcal => return,
        };
        let record = match record {
            Ok(rec) => rec,
            Err(err) => {
                notifications::error(err.to_string());
                return;
            }
        };
        let Some(gds) = Gds::try_current() else {
            return;
        };
        let headless = self.is_headless();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        self.accounts.oauth_cancel.with_value(|cell| {
            if let Some(prev) = cell.borrow_mut().replace(cancel_tx) {
                let _ = prev.send(());
            }
        });
        self.accounts.oauth_busy.set(true);
        let acct_name = record.display_name.clone();
        self.accounts
            .last_status
            .set(format!("Waiting for browser sign-in for \"{acct_name}\"…"));

        let req = OAuthConnectRequest {
            account_id: record.id.clone(),
            display_name: record.display_name.clone(),
            kind,
            client_id,
            client_secret,
            login_hint: record.username.clone(),
            headless,
            scope: gds.tasks().scope(),
        };
        drop(gds.tasks().spawn_ui(
            "Connect OAuth2 Calendar Account",
            async move { run_oauth_connect(req, cancel_rx).await },
            move |result| {
                self.accounts.oauth_busy.set(false);
                self.accounts.oauth_cancel.with_value(|cell| {
                    let _ = cell.borrow_mut().take();
                });
                match result {
                    Ok(Ok(())) => {
                        let mut registry = AccountsRegistry {
                            accounts: self.accounts.records.get_untracked(),
                        };
                        let id = record.id.clone();
                        registry.upsert(record);
                        self.accounts.save_records(registry.accounts);
                        self.sync_account(&id);
                    }
                    Ok(Err(OAuthError::Cancelled)) => {
                        let msg = format!("Cancelled sign-in for \"{acct_name}\"");
                        self.accounts.last_status.set(msg.clone());
                        notifications::info(msg);
                    }
                    Ok(Err(err)) => {
                        let msg = format!("OAuth2 sign-in failed for \"{acct_name}\": {err}");
                        self.accounts.last_status.set(msg.clone());
                        notifications::error(msg);
                    }
                    Err(err) => {
                        let msg = format!("OAuth2 task failed for \"{acct_name}\": {err}");
                        self.accounts.last_status.set(msg.clone());
                        notifications::error(msg);
                    }
                }
            },
        ));
    }
}

pub(super) struct OAuthConnectRequest {
    account_id: String,
    display_name: String,
    kind: AccountKind,
    client_id: String,
    client_secret: String,
    login_hint: String,
    headless: bool,
    scope: gds::service::task_manager::Scope,
}

pub(super) async fn run_oauth_connect(
    req: OAuthConnectRequest,
    cancel_rx: oneshot::Receiver<()>,
) -> Result<(), OAuthError> {
    let endpoints = endpoints_for(req.kind)?;
    let callback = LoopbackOAuthCallback::bind("/oauth2/callback").await?;
    let redirect_uri = callback.redirect_uri().to_owned();
    let pkce = PkceChallenge::generate();
    let hint = (!req.login_hint.trim().is_empty()).then_some(req.login_hint.as_str());
    let auth_url = callback.authorization_url(&endpoints, &req.client_id, &pkce, hint)?;

    if !req.headless
        && let Err(err) = crate::features::workspace_state::portal_io::open_external_uri(
            req.scope,
            auth_url.to_string(),
        )
        .await
    {
        return Err(OAuthError::Io(std::io::Error::other(format!(
            "failed to open browser for OAuth2 sign-in: {err}"
        ))));
    }

    let code = callback.wait_for_code(&pkce.state, cancel_rx).await?;
    let secret = (!req.client_secret.trim().is_empty()).then_some(req.client_secret.as_str());
    let grant = exchange_code(
        &endpoints.token_url,
        &req.client_id,
        secret,
        &redirect_uri,
        &code,
        &pkce.verifier,
        Utc::now().timestamp(),
        None,
    )
    .await?;

    if !req.headless {
        CredentialStore::system()
            .store(
                &req.account_id,
                &item_label(&req.display_name, &req.account_id),
                &AccountSecret::OAuth(grant),
            )
            .await
            .map_err(|err| OAuthError::Keyring(err.to_string()))?;
    }
    Ok(())
}

pub(super) async fn sync_google_account(
    client: GoogleCalendarClient,
    account: &AccountRecord,
    vdir_root: &Path,
    mut store: CalendarStore,
    todos: Vec<TodoItem>,
    headless: bool,
) -> Result<AccountSyncOutcome, String> {
    let endpoints = OAuthEndpoints::google();
    let access_token = load_fresh_token(account, &endpoints, headless).await?;
    let calendars = client
        .list_calendars(&access_token)
        .await
        .map_err(|err| err.to_string())?;

    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let state_path = AccountsRegistry::account_sync_state_path(vdir_root, &account.id);
    let mut state = CloudSyncState::load(&state_path).unwrap_or_default();

    let mut pulled = 0_usize;
    let mut pushed = 0_usize;
    let mut deleted_local = 0_usize;
    let mut deleted_remote = 0_usize;
    let mut conflicts = 0_usize;

    for remote in &calendars {
        let report = client
            .sync_calendar(
                &access_token,
                remote,
                &mut store,
                Some(&mut repo),
                &mut state,
            )
            .await
            .map_err(|err| err.to_string())?;
        pulled += report.pulled;
        pushed += report.pushed;
        deleted_local += report.deleted_local;
        deleted_remote += report.deleted_remote;
        conflicts += report.conflicts.len();
    }
    let _ = state.save(&state_path);
    Ok(AccountSyncOutcome {
        store,
        todos,
        summary: format!(
            "{}: pulled {pulled}, pushed {pushed}, del -{deleted_local}/↑{deleted_remote}, {conflicts} conflict(s)",
            account.display_name
        ),
        had_warning: conflicts > 0,
    })
}

pub(super) async fn sync_microsoft_account(
    client: MicrosoftGraphClient,
    account: &AccountRecord,
    vdir_root: &Path,
    mut store: CalendarStore,
    todos: Vec<TodoItem>,
    headless: bool,
) -> Result<AccountSyncOutcome, String> {
    let endpoints = OAuthEndpoints::microsoft("common");
    let access_token = load_fresh_token(account, &endpoints, headless).await?;
    let calendars = client
        .list_calendars(&access_token)
        .await
        .map_err(|err| err.to_string())?;

    let today = Utc::now().date_naive();
    let window = DateWindow::new(today - Duration::days(365), today + Duration::days(730));
    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let state_path = AccountsRegistry::account_sync_state_path(vdir_root, &account.id);
    let mut state = CloudSyncState::load(&state_path).unwrap_or_default();

    let mut pulled = 0_usize;
    let mut pushed = 0_usize;
    let mut deleted_local = 0_usize;
    let mut deleted_remote = 0_usize;
    let mut conflicts = 0_usize;

    for remote in &calendars {
        let report = client
            .sync_calendar(
                &access_token,
                remote,
                window,
                &mut store,
                Some(&mut repo),
                &mut state,
            )
            .await
            .map_err(|err| err.to_string())?;
        pulled += report.pulled;
        pushed += report.pushed;
        deleted_local += report.deleted_local;
        deleted_remote += report.deleted_remote;
        conflicts += report.conflicts.len();
    }
    let _ = state.save(&state_path);
    Ok(AccountSyncOutcome {
        store,
        todos,
        summary: format!(
            "{}: pulled {pulled}, pushed {pushed}, del -{deleted_local}/↑{deleted_remote}, {conflicts} conflict(s)",
            account.display_name
        ),
        had_warning: conflicts > 0,
    })
}

fn endpoints_for(kind: AccountKind) -> Result<OAuthEndpoints, OAuthError> {
    match kind {
        AccountKind::Google => Ok(OAuthEndpoints::google()),
        AccountKind::Microsoft => Ok(OAuthEndpoints::microsoft("common")),
        other => Err(OAuthError::InvalidConfig(format!(
            "account kind {other:?} does not use OAuth2"
        ))),
    }
}

async fn load_fresh_token(
    account: &AccountRecord,
    endpoints: &OAuthEndpoints,
    headless: bool,
) -> Result<String, String> {
    if headless {
        return Err("OAuth2 sync requires a system keyring credential".to_owned());
    }
    let client_id = account
        .custom_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing OAuth2 client ID for account".to_owned())?;
    let grant = ensure_fresh_access_token(
        &account.id,
        &account.display_name,
        &endpoints.token_url,
        client_id,
        &CredentialStore::system(),
        Utc::now().timestamp(),
        None,
    )
    .await
    .map_err(|err| err.to_string())?;
    Ok(grant.access_token)
}
