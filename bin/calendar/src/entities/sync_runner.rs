//! UI-free multi-account synchronization runner shared by background daemon and headless callers.

use std::path::Path;
use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};

use super::accounts::{AccountKind, AccountRecord, AccountsRegistry};
use super::caldav::{
    CalDavAccount, CalDavClient, CalDavCredentials, CalDavSyncEngine, CalDavSyncState,
};
use super::keyring::{AccountSecret, CredentialStore};
use super::model::{CalendarCollection, CalendarColor, CalendarId, PaletteRole, SourceKind};
use super::oauth::{OAuthEndpoints, ensure_fresh_access_token};
use super::providers::{CloudSyncState, GoogleCalendarClient, MicrosoftGraphClient};
use super::recurrence::DateWindow;
use super::store::CalendarStore;
use super::todos::TodoItem;
use super::vdir::VdirRepository;

/// Synchronizes a single configured account or `webcal://` feed directly against `vdir_root`,
/// `store`, and `todos` without any UI dependencies.
///
/// # Errors
///
/// Returns a descriptive error string when credential refresh, remote transport, or local vdir
/// persistence fails.
pub async fn sync_account_headless(
    account: &AccountRecord,
    vdir_root: &Path,
    store: &mut CalendarStore,
    todos: &mut Vec<TodoItem>,
    creds: &CredentialStore,
    now: DateTime<Utc>,
) -> Result<String, String> {
    match account.kind {
        AccountKind::CalDav => sync_caldav_headless(account, vdir_root, store, todos, creds).await,
        AccountKind::Webcal => sync_webcal_headless(account, vdir_root, store).await,
        AccountKind::Google => sync_google_headless(account, vdir_root, store, creds, now).await,
        AccountKind::Microsoft => {
            sync_microsoft_headless(account, vdir_root, store, creds, now).await
        }
    }
}

async fn sync_caldav_headless(
    account: &AccountRecord,
    vdir_root: &Path,
    store: &mut CalendarStore,
    todos: &mut Vec<TodoItem>,
    creds: &CredentialStore,
) -> Result<String, String> {
    let credentials = match creds.load(&account.id).await {
        Ok(Some(AccountSecret::Password { password })) => Some(CalDavCredentials {
            username: account.username.clone(),
            password,
        }),
        Ok(Some(AccountSecret::OAuth(_)) | None) => None,
        Err(err) => {
            tracing::debug!(account = %account.id, %err, "keyring load failed during headless sync");
            None
        }
    };
    let client = CalDavClient::new();
    let dav_account = CalDavAccount {
        base_url: account.server_url.clone(),
        credentials,
    };
    let home_url = discover_caldav_home(&client, &dav_account, &account.server_url).await;
    let collections = client
        .list_collections(&dav_account, &home_url)
        .await
        .map_err(|err| err.to_string())?;

    let engine = CalDavSyncEngine::new(client);
    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let state_path = AccountsRegistry::account_sync_state_path(vdir_root, &account.id);
    let mut state = CalDavSyncState::load(&state_path).unwrap_or_default();

    let mut pulled = 0_usize;
    let mut pushed = 0_usize;
    let mut todos_pulled = 0_usize;
    let mut todos_pushed = 0_usize;
    let mut conflicts = 0_usize;

    for remote in &collections {
        let report = engine
            .sync_collection_with_todos(
                &dav_account,
                remote,
                store,
                Some(&mut repo),
                Some(todos),
                &mut state,
            )
            .await
            .map_err(|err| err.to_string())?;
        pulled += report.pulled;
        pushed += report.pushed;
        todos_pulled += report.todos_pulled;
        todos_pushed += report.todos_pushed;
        conflicts += report.conflicts.len();
    }
    let _ = state.save(&state_path);
    Ok(format!(
        "{}: pulled {pulled}, pushed {pushed}, todos +{todos_pulled}/↑{todos_pushed}, {conflicts} conflict(s)",
        account.display_name
    ))
}

async fn sync_webcal_headless(
    account: &AccountRecord,
    vdir_root: &Path,
    store: &mut CalendarStore,
) -> Result<String, String> {
    let client = CalDavClient::new();
    let slug = account
        .calendar_slug
        .as_deref()
        .and_then(|s| CalendarId::from_str(s).ok())
        .unwrap_or_else(|| CalendarId::slugify(&account.display_name));
    let doc = client
        .fetch_webcal_feed(&account.server_url, &slug)
        .await
        .map_err(|err| err.to_string())?;
    let count = doc.events.len();
    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let mut col = store.collection(&slug).cloned().unwrap_or_else(|| {
        let mut created = CalendarCollection::local(
            slug.clone(),
            &account.display_name,
            CalendarColor::from(PaletteRole::Purple),
        );
        created.source = SourceKind::WebcalFeed;
        created.read_only = true;
        created.description = format!("Subscribed via {}", account.server_url);
        created
    });
    col.source = SourceKind::WebcalFeed;
    col.description = format!("Subscribed via {}", account.server_url);
    col.read_only = false;
    store.upsert_collection(col.clone());
    let changes = store.import(doc, &slug).map_err(|err| err.to_string())?;
    col.read_only = true;
    store.upsert_collection(col.clone());
    repo.save_collection(&col).map_err(|err| err.to_string())?;
    repo.persist(store, &changes)
        .map_err(|err| err.to_string())?;
    Ok(format!(
        "{}: imported {count} webcal event(s)",
        account.display_name
    ))
}

async fn sync_google_headless(
    account: &AccountRecord,
    vdir_root: &Path,
    store: &mut CalendarStore,
    creds: &CredentialStore,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let client_id = require_oauth_client_id(account)?;
    let endpoints = OAuthEndpoints::google();
    let grant = ensure_fresh_access_token(
        &account.id,
        &account.display_name,
        &endpoints.token_url,
        client_id,
        creds,
        now.timestamp(),
        None,
    )
    .await
    .map_err(|err| err.to_string())?;

    let client = GoogleCalendarClient::new();
    let calendars = client
        .list_calendars(&grant.access_token)
        .await
        .map_err(|err| err.to_string())?;
    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let state_path = AccountsRegistry::account_sync_state_path(vdir_root, &account.id);
    let mut state = CloudSyncState::load(&state_path).unwrap_or_default();

    let (mut pulled, mut pushed, mut conflicts) = (0_usize, 0_usize, 0_usize);
    for remote in &calendars {
        let report = client
            .sync_calendar(
                &grant.access_token,
                remote,
                store,
                Some(&mut repo),
                &mut state,
            )
            .await
            .map_err(|err| err.to_string())?;
        pulled += report.pulled;
        pushed += report.pushed;
        conflicts += report.conflicts.len();
    }
    let _ = state.save(&state_path);
    Ok(format!(
        "{}: pulled {pulled}, pushed {pushed}, {conflicts} conflict(s)",
        account.display_name
    ))
}

async fn sync_microsoft_headless(
    account: &AccountRecord,
    vdir_root: &Path,
    store: &mut CalendarStore,
    creds: &CredentialStore,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let client_id = require_oauth_client_id(account)?;
    let endpoints = OAuthEndpoints::microsoft("common");
    let grant = ensure_fresh_access_token(
        &account.id,
        &account.display_name,
        &endpoints.token_url,
        client_id,
        creds,
        now.timestamp(),
        None,
    )
    .await
    .map_err(|err| err.to_string())?;

    let client = MicrosoftGraphClient::new();
    let calendars = client
        .list_calendars(&grant.access_token)
        .await
        .map_err(|err| err.to_string())?;
    let today = now.date_naive();
    let window = DateWindow::new(today - Duration::days(365), today + Duration::days(730));
    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let state_path = AccountsRegistry::account_sync_state_path(vdir_root, &account.id);
    let mut state = CloudSyncState::load(&state_path).unwrap_or_default();

    let (mut pulled, mut pushed, mut conflicts) = (0_usize, 0_usize, 0_usize);
    for remote in &calendars {
        let report = client
            .sync_calendar(
                &grant.access_token,
                remote,
                window,
                store,
                Some(&mut repo),
                &mut state,
            )
            .await
            .map_err(|err| err.to_string())?;
        pulled += report.pulled;
        pushed += report.pushed;
        conflicts += report.conflicts.len();
    }
    let _ = state.save(&state_path);
    Ok(format!(
        "{}: pulled {pulled}, pushed {pushed}, {conflicts} conflict(s)",
        account.display_name
    ))
}

fn require_oauth_client_id(account: &AccountRecord) -> Result<&str, String> {
    account
        .custom_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing OAuth2 client ID for account".to_owned())
}

async fn discover_caldav_home(
    client: &CalDavClient,
    account: &CalDavAccount,
    server_url: &str,
) -> String {
    if let Ok(home) = client.discover_calendar_home_from_well_known(account).await {
        return home;
    }
    if let Ok(principal) = client.discover_principal(account, server_url).await
        && let Ok(home) = client.discover_calendar_home(account, &principal).await
    {
        return home;
    }
    server_url.to_owned()
}
