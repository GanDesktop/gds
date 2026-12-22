//! Multi-account registry persistence, keyring credential coordination, and async CalDAV,
//! Google Calendar, Microsoft 365 Graph, and `webcal://`/`webcals://` synchronization controller.

mod oauth_flow;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use gds::{app::Gds, ui::notifications};
use tokio::sync::oneshot;
use zgui::{prelude::*, reactive::on_cleanup_local};

use super::CalendarController;
use crate::entities::{
    AccountKind, AccountRecord, AccountSecret, AccountsRegistry, CalDavAccount, CalDavClient,
    CalDavCredentials, CalDavSyncEngine, CalDavSyncState, CalendarCollection, CalendarColor,
    CalendarId, CalendarStore, CredentialStore, PaletteRole, SourceKind, SyncProvider, TodoItem,
    VdirRepository, item_label,
};

/// Active tab mode inside [`crate::widgets::account_dialog::AccountDialog`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccountDialogMode {
    #[default]
    CalDav,
    Google,
    Microsoft,
    Webcal,
}

/// Reactive window-scoped state for configured remote accounts and subscriptions.
#[derive(Clone, Copy)]
pub struct AccountsSyncService {
    path: StoredValue<Option<PathBuf>, LocalStorage>,
    oauth_cancel: StoredValue<RefCell<Option<oneshot::Sender<()>>>, LocalStorage>,
    pub records: RwSignal<Vec<AccountRecord>, LocalStorage>,
    pub syncing_id: RwSignal<Option<String>, LocalStorage>,
    pub oauth_busy: RwSignal<bool, LocalStorage>,
    pub last_status: RwSignal<String, LocalStorage>,
    pub dialog_open: RwSignal<bool, LocalStorage>,
    pub dialog_gen: RwSignal<u64, LocalStorage>,
    pub dialog_mode: RwSignal<AccountDialogMode, LocalStorage>,
    pub dialog_prefill_name: RwSignal<String, LocalStorage>,
    pub dialog_prefill_url: RwSignal<String, LocalStorage>,
}

impl AccountsSyncService {
    /// Creates the service, loading `$XDG_CONFIG_HOME/gds/app/calendar/accounts.toml` outside
    /// headless mode so E2E tests never read or modify user configuration.
    pub fn new(headless: bool) -> Self {
        let (path, records) = if headless {
            (None, Vec::new())
        } else {
            let path = AccountsRegistry::default_accounts_path();
            let loaded = path
                .as_deref()
                .and_then(|p| AccountsRegistry::load(p).ok())
                .map(|r| r.accounts)
                .unwrap_or_default();
            (path, loaded)
        };
        let oauth_cancel = StoredValue::new_local(RefCell::new(None::<oneshot::Sender<()>>));
        on_cleanup_local(move || {
            let _ = oauth_cancel.try_with_value(|cell| {
                if let Some(tx) = cell.borrow_mut().take() {
                    let _ = tx.send(());
                }
            });
        });
        Self {
            path: StoredValue::new_local(path),
            oauth_cancel,
            records: RwSignal::new_local(records),
            syncing_id: RwSignal::new_local(None),
            oauth_busy: RwSignal::new_local(false),
            last_status: RwSignal::new_local(String::new()),
            dialog_open: RwSignal::new_local(false),
            dialog_gen: RwSignal::new_local(0),
            dialog_mode: RwSignal::new_local(AccountDialogMode::CalDav),
            dialog_prefill_name: RwSignal::new_local(String::new()),
            dialog_prefill_url: RwSignal::new_local(String::new()),
        }
    }

    fn save_records(self, records: Vec<AccountRecord>) {
        self.records.set(records.clone());
        let maybe_path = self.path.get_value();
        if let Some(path) = maybe_path {
            let registry = AccountsRegistry { accounts: records };
            if let Err(err) = registry.save(&path) {
                notifications::error(format!("Could not save accounts registry: {err}"));
            }
        }
    }
}

pub(super) struct AccountSyncOutcome {
    store: CalendarStore,
    todos: Vec<TodoItem>,
    summary: String,
    had_warning: bool,
}

impl CalendarController {
    /// Opens the Account & Subscription dialog pre-selected for adding a CalDAV server.
    pub fn open_add_caldav_dialog(self) {
        self.accounts.dialog_mode.set(AccountDialogMode::CalDav);
        self.accounts.dialog_prefill_name.set(String::new());
        self.accounts.dialog_prefill_url.set(String::new());
        self.accounts.dialog_gen.update(|g| *g = g.wrapping_add(1));
        self.accounts.dialog_open.set(true);
    }

    /// Opens the Account & Subscription dialog pre-filled with a `webcal://`/`webcals://` URL.
    pub fn open_subscribe_webcal_dialog(self, url: String, name: String) {
        self.accounts.dialog_mode.set(AccountDialogMode::Webcal);
        self.accounts.dialog_prefill_name.set(name);
        self.accounts.dialog_prefill_url.set(url);
        self.accounts.dialog_gen.update(|g| *g = g.wrapping_add(1));
        self.accounts.dialog_open.set(true);
    }

    /// Saves a CalDAV account record (storing any password exclusively in the system keyring)
    /// and immediately triggers an initial sync.
    pub fn save_and_sync_caldav_account(
        self,
        display_name: String,
        server_url: String,
        username: String,
        password: String,
        refresh_interval_min: u32,
    ) {
        let record = match AccountRecord::new_caldav(
            display_name,
            server_url,
            username,
            refresh_interval_min,
        ) {
            Ok(rec) => rec,
            Err(err) => {
                notifications::error(err.to_string());
                return;
            }
        };
        let headless = self.is_headless();
        let Some(gds) = Gds::try_current() else {
            let mut next = self.accounts.records.get_untracked();
            next.push(record);
            self.accounts.save_records(next);
            return;
        };

        let label = item_label(&record.display_name, &record.id);
        let id_for_store = record.id.clone();
        let name_for_msg = record.display_name.clone();
        drop(gds.tasks().spawn_ui(
            "Store CalDAV Credential",
            async move {
                if !headless && !password.is_empty() {
                    let secret = AccountSecret::Password { password };
                    CredentialStore::system()
                        .store(&id_for_store, &label, &secret)
                        .await
                        .map_err(|err| err.to_string())?;
                }
                Ok::<(), String>(())
            },
            move |result| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => {
                        notifications::warning(format!(
                            "Added \"{name_for_msg}\" without saving password to keyring: {err}"
                        ));
                    }
                    Err(err) => {
                        notifications::warning(format!(
                            "Added \"{name_for_msg}\" without saving password: {err}"
                        ));
                    }
                }
                let mut registry = AccountsRegistry {
                    accounts: self.accounts.records.get_untracked(),
                };
                let id = record.id.clone();
                registry.upsert(record);
                self.accounts.save_records(registry.accounts);
                self.sync_account(&id);
            },
        ));
    }

    /// Subscribes to a read-only `webcal://`, `webcals://`, or `http(s)://` `.ics` feed,
    /// deduplicating by URL, persisting to `accounts.toml`, and syncing immediately.
    pub fn subscribe_webcal_account(
        self,
        display_name: String,
        feed_url: String,
        refresh_interval_min: u32,
    ) {
        let mut registry = AccountsRegistry {
            accounts: self.accounts.records.get_untracked(),
        };
        if let Some(existing) = registry.find_by_url(AccountKind::Webcal, &feed_url) {
            let id = existing.id.clone();
            let name = existing.display_name.clone();
            notifications::info(format!(
                "Already subscribed to \"{name}\" — refreshing feed"
            ));
            self.sync_account(&id);
            return;
        }
        let record = match AccountRecord::new_webcal(display_name, feed_url, refresh_interval_min) {
            Ok(rec) => rec,
            Err(err) => {
                notifications::error(err.to_string());
                return;
            }
        };
        let id = record.id.clone();
        registry.upsert(record);
        self.accounts.save_records(registry.accounts);
        self.sync_account(&id);
    }

    /// Removes an account from `accounts.toml` and deletes any stored keyring credential.
    pub fn remove_account(self, account_id: String) {
        let mut registry = AccountsRegistry {
            accounts: self.accounts.records.get_untracked(),
        };
        let Some(removed) = registry.remove(&account_id) else {
            return;
        };
        self.accounts.save_records(registry.accounts);
        let msg = format!("Removed account \"{}\"", removed.display_name);
        self.accounts.last_status.set(msg.clone());
        self.status_text.set(msg.clone());
        notifications::info(msg);

        if !self.is_headless()
            && let Some(gds) = Gds::try_current()
        {
            drop(gds.tasks().spawn_ui(
                "Delete Account Credential",
                async move {
                    let _ = CredentialStore::system().delete(&account_id).await;
                },
                |_| {},
            ));
        }
    }

    /// Synchronizes one configured account or webcal subscription by ID.
    pub fn sync_account(self, account_id: &str) {
        if self.accounts.syncing_id.get_untracked().is_some() {
            notifications::info("Another account sync is already in progress");
            return;
        }
        let Some(account) = self
            .accounts
            .records
            .get_untracked()
            .into_iter()
            .find(|a| a.id == account_id)
        else {
            return;
        };
        let Some(gds) = Gds::try_current() else {
            return;
        };

        let headless = self.is_headless();
        let vdir_root = self.vdir_root_path();
        let store = self.snapshot_store();
        let todos = self.todos.get_untracked();
        let account_name = account.display_name.clone();
        self.accounts.syncing_id.set(Some(account.id.clone()));

        drop(gds.tasks().spawn_ui(
            "Sync Calendar Account",
            async move { sync_single_account(&account, &vdir_root, store, todos, headless).await },
            move |result| {
                self.accounts.syncing_id.set(None);
                match result {
                    Ok(Ok(outcome)) => {
                        self.replace_store(outcome.store);
                        self.todos.set(outcome.todos);
                        self.accounts.last_status.set(outcome.summary.clone());
                        self.status_text.set(outcome.summary.clone());
                        if outcome.had_warning {
                            notifications::warning(outcome.summary);
                        } else {
                            notifications::success(outcome.summary);
                        }
                    }
                    Ok(Err(err)) => {
                        let msg = format!("Sync failed for \"{account_name}\": {err}");
                        self.accounts.last_status.set(msg.clone());
                        self.status_text.set(msg.clone());
                        notifications::error(msg);
                    }
                    Err(err) => {
                        let msg = format!("Sync task failed for \"{account_name}\": {err}");
                        self.accounts.last_status.set(msg.clone());
                        notifications::error(msg);
                    }
                }
            },
        ));
    }

    /// Sequentially synchronizes all enabled remote accounts and subscriptions in one async task.
    pub fn sync_all_accounts(self) {
        if self.accounts.syncing_id.get_untracked().is_some() {
            notifications::info("Another account sync is already in progress");
            return;
        }
        let targets: Vec<AccountRecord> = self
            .accounts
            .records
            .get_untracked()
            .into_iter()
            .filter(|a| a.enabled)
            .collect();
        if targets.is_empty() {
            notifications::info("No enabled accounts to sync");
            return;
        }
        let Some(gds) = Gds::try_current() else {
            return;
        };

        let headless = self.is_headless();
        let vdir_root = self.vdir_root_path();
        let mut store = self.snapshot_store();
        let mut todos = self.todos.get_untracked();
        self.accounts.syncing_id.set(Some("all".to_owned()));

        drop(gds.tasks().spawn_ui(
            "Sync All Calendar Accounts",
            async move {
                let mut ok_count = 0_usize;
                let mut errors = Vec::new();
                let mut had_warning = false;
                for account in &targets {
                    match sync_single_account(
                        account,
                        &vdir_root,
                        store.clone(),
                        todos.clone(),
                        headless,
                    )
                    .await
                    {
                        Ok(outcome) => {
                            store = outcome.store;
                            todos = outcome.todos;
                            had_warning |= outcome.had_warning;
                            ok_count += 1;
                        }
                        Err(err) => {
                            had_warning = true;
                            errors.push(format!("{}: {err}", account.display_name));
                        }
                    }
                }
                let summary = if errors.is_empty() {
                    format!("Synced {ok_count} account(s)")
                } else {
                    format!(
                        "Synced {ok_count} account(s); {} failed ({})",
                        errors.len(),
                        errors.join("; ")
                    )
                };
                AccountSyncOutcome {
                    store,
                    todos,
                    summary,
                    had_warning,
                }
            },
            move |result| {
                self.accounts.syncing_id.set(None);
                match result {
                    Ok(outcome) => {
                        self.replace_store(outcome.store);
                        self.todos.set(outcome.todos);
                        self.accounts.last_status.set(outcome.summary.clone());
                        self.status_text.set(outcome.summary.clone());
                        if outcome.had_warning {
                            notifications::warning(outcome.summary);
                        } else {
                            notifications::success(outcome.summary);
                        }
                    }
                    Err(err) => {
                        let msg = format!("Sync-all task failed: {err}");
                        self.accounts.last_status.set(msg.clone());
                        notifications::error(msg);
                    }
                }
            },
        ));
    }
}

async fn sync_single_account(
    account: &AccountRecord,
    vdir_root: &Path,
    mut store: CalendarStore,
    mut todos: Vec<TodoItem>,
    headless: bool,
) -> Result<AccountSyncOutcome, String> {
    match SyncProvider::for_kind(account.kind) {
        SyncProvider::CalDav(client) => {
            let mut credentials = None;
            let mut had_warning = false;
            if !headless {
                match CredentialStore::system().load(&account.id).await {
                    Ok(Some(AccountSecret::Password { password })) => {
                        credentials = Some(CalDavCredentials {
                            username: account.username.clone(),
                            password,
                        });
                    }
                    Ok(Some(AccountSecret::OAuth(_)) | None) => {}
                    Err(_) => {
                        had_warning = true;
                    }
                }
            }
            let dav_account = CalDavAccount {
                base_url: account.server_url.clone(),
                credentials,
            };
            let home_url =
                discover_home_with_fallback(&client, &dav_account, &account.server_url).await;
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
                        &mut store,
                        Some(&mut repo),
                        Some(&mut todos),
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
            had_warning |= conflicts > 0;
            let summary = format!(
                "{}: pulled {pulled}, pushed {pushed}, todos +{todos_pulled}/↑{todos_pushed}, {conflicts} conflict(s)",
                account.display_name
            );
            Ok(AccountSyncOutcome {
                store,
                todos,
                summary,
                had_warning,
            })
        }
        SyncProvider::Webcal(client) => {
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
            repo.persist(&store, &changes)
                .map_err(|err| err.to_string())?;
            Ok(AccountSyncOutcome {
                store,
                todos,
                summary: format!("{}: imported {count} webcal event(s)", account.display_name),
                had_warning: false,
            })
        }
        SyncProvider::Google(client) => {
            oauth_flow::sync_google_account(client, account, vdir_root, store, todos, headless)
                .await
        }
        SyncProvider::Microsoft(client) => {
            oauth_flow::sync_microsoft_account(client, account, vdir_root, store, todos, headless)
                .await
        }
    }
}

async fn discover_home_with_fallback(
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
