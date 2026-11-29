use super::super::*;
use ::smb::{
    Client as SmbClient, ClientConfig, CreateOptions, Directory, FileAccessMask, FileAttributes,
    FileBasicInformation, FileCreateArgs, FileDirectoryInformation, FileDispositionInformation,
    FileRenameInformation, FileStandardInformation, Resource, ResourceHandle, UncPath,
};
use futures_lite::StreamExt;
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex as SyncMutex, PoisonError},
    time::Duration,
};
use tokio::sync::watch;

const STALE_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryPolicy {
    /// Read-only or non-mutating handle opens safe to replay after any connection fault.
    Idempotent,
    /// Mutating `FILE_CREATE` requests (`mkdir`, `create_new`): only replay when the fault
    /// proves the request was rejected before creation, never on ambiguous mid-flight I/O.
    NonIdempotentCreate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmbFailureKind {
    /// Domain, filesystem, authentication, or argument failure; keep the active generation.
    Terminal,
    /// Connection/session/tree fault proving the request did not execute on the server.
    RejectedBeforeExecution,
    /// Mid-flight transport/timeout fault where server execution outcome is uncertain.
    AmbiguousTransport,
}

impl SmbFailureKind {
    fn should_rotate(self) -> bool {
        !matches!(self, Self::Terminal)
    }

    fn should_retry(self, policy: RetryPolicy) -> bool {
        match self {
            Self::Terminal => false,
            Self::RejectedBeforeExecution => true,
            Self::AmbiguousTransport => matches!(policy, RetryPolicy::Idempotent),
        }
    }
}

struct ClassifiedError {
    error: Error,
    kind: SmbFailureKind,
}

impl ClassifiedError {
    fn new(error: Error, kind: SmbFailureKind) -> Self {
        Self { error, kind }
    }

    fn terminal(error: Error) -> Self {
        Self {
            error,
            kind: SmbFailureKind::Terminal,
        }
    }

    fn protocol(operation: &'static str, error: ::smb::Error) -> Self {
        let kind = classify_smb_error(&error);
        Self {
            error: Error::protocol(operation, error),
            kind,
        }
    }
}

struct ShareUnc {
    share: String,
    unc: UncPath,
}

struct OpenedResource {
    resource: Resource,
    generation_id: u64,
}

struct FinishOutcome<T> {
    result: Result<T, Error>,
    should_rotate: bool,
}

fn classify_smb_error(error: &::smb::Error) -> SmbFailureKind {
    use ::smb::{Error as SmbError, Status, transport::TransportError};

    // Standard MS-ERREF transport-disconnect NTSTATUS codes not named in `smb-msg`'s enum.
    const STATUS_CONNECTION_DISCONNECTED: u32 = 0xC000_020C;
    const STATUS_CONNECTION_RESET: u32 = 0xC000_020D;
    const STATUS_CONNECTION_ABORTED: u32 = 0xC000_023C;

    match error {
        SmbError::ConnectionStopped
        | SmbError::ChannelNotFound(_, _)
        | SmbError::TransportError(TransportError::NotConnected) => {
            SmbFailureKind::RejectedBeforeExecution
        }
        SmbError::ReceivedErrorMessage(status, _) | SmbError::UnexpectedMessageStatus(status) => {
            match *status {
                Status::U32_NETWORK_NAME_DELETED
                | Status::U32_USER_SESSION_DELETED
                | Status::U32_NETWORK_SESSION_EXPIRED
                | Status::U32_SMB_BAD_TID
                | Status::U32_SMB_BAD_UID => SmbFailureKind::RejectedBeforeExecution,
                STATUS_CONNECTION_DISCONNECTED
                | STATUS_CONNECTION_RESET
                | STATUS_CONNECTION_ABORTED => SmbFailureKind::AmbiguousTransport,
                _ => SmbFailureKind::Terminal,
            }
        }
        SmbError::IoError(_)
        | SmbError::OperationTimeout(_, _)
        | SmbError::TransportError(TransportError::IoError(_) | TransportError::Timeout(_)) => {
            SmbFailureKind::AmbiguousTransport
        }
        _ => SmbFailureKind::Terminal,
    }
}

trait SmbBackend: Send + Sync + 'static {
    type Handle: Send + Sync + 'static;

    fn create_client(&self) -> Self::Handle;
    fn connect_share(
        &self,
        client: &Self::Handle,
        share: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn close_client(&self, client: &Self::Handle)
    -> impl Future<Output = Result<(), Error>> + Send;
    fn close_stale_client(&self, client: &Self::Handle) -> impl Future<Output = ()> + Send {
        async move {
            if let Err(error) = self.close_client(client).await {
                tracing::debug!(%error, "failed to close replaced SMB client generation");
            }
        }
    }
}

struct LiveSmbBackend {
    server: String,
    user: String,
    credentials: Credentials,
}

impl LiveSmbBackend {
    fn client_config(&self) -> ClientConfig {
        let mut config = ClientConfig::default();
        config.connection.allow_unsigned_guest_access =
            self.user == "guest" && self.credentials.password.is_empty();
        config
    }
}

impl SmbBackend for LiveSmbBackend {
    type Handle = SmbClient;

    fn create_client(&self) -> Self::Handle {
        SmbClient::new(self.client_config())
    }

    async fn connect_share(&self, client: &Self::Handle, share: &str) -> Result<(), Error> {
        if share == "IPC$" {
            client
                .ipc_connect(&self.server, &self.user, self.credentials.password.clone())
                .await
                .map_err(|e| Error::protocol("SMB IPC connection", e))
        } else {
            let unc = UncPath::new(&self.server)
                .and_then(|v| v.with_share(share))
                .map_err(|e| Error::protocol("SMB path", e))?;
            client
                .share_connect(&unc, &self.user, self.credentials.password.clone())
                .await
                .map_err(|e| Error::protocol("SMB share connection", e))
        }
    }

    async fn close_client(&self, client: &Self::Handle) -> Result<(), Error> {
        client
            .close()
            .await
            .map_err(|e| Error::protocol("SMB disconnect", e))
    }

    async fn close_stale_client(&self, client: &Self::Handle) {
        match tokio::time::timeout(STALE_CLOSE_TIMEOUT, client.close()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::debug!(%error, "failed to close replaced SMB client generation");
            }
            Err(_) => {
                tracing::debug!("timed out closing replaced SMB client generation");
            }
        }
    }
}

#[derive(Clone)]
enum ConnectSignal {
    Pending,
    Connected,
    Failed(Arc<str>),
    Rotated,
    Cancelled,
    Closed,
}

enum ShareSlot {
    Connecting(Arc<watch::Sender<ConnectSignal>>),
    Connected,
}

struct Generation<C> {
    id: u64,
    client: Arc<C>,
    shares: HashMap<String, ShareSlot>,
}

impl<C> Generation<C> {
    fn new(id: u64, client: C) -> Self {
        Self {
            id,
            client: Arc::new(client),
            shares: HashMap::new(),
        }
    }
}

enum PoolState<C> {
    Open(Generation<C>),
    Closed,
}

struct ShareLease<C> {
    generation_id: u64,
    client: Arc<C>,
    used_cached: bool,
}

fn closed_session_error() -> Error {
    Error::protocol("SMB session", anyhow::anyhow!("SMB session is closed"))
}

struct ConnectingGuard<'a, C> {
    state: &'a SyncMutex<PoolState<C>>,
    generation_id: u64,
    share: String,
    tx: Arc<watch::Sender<ConnectSignal>>,
    armed: bool,
}

impl<'a, C> ConnectingGuard<'a, C> {
    fn new(
        state: &'a SyncMutex<PoolState<C>>,
        generation_id: u64,
        share: String,
        tx: Arc<watch::Sender<ConnectSignal>>,
    ) -> Self {
        Self {
            state,
            generation_id,
            share,
            tx,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<C> Drop for ConnectingGuard<'_, C> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let PoolState::Open(generation) = &mut *guard
                && generation.id == self.generation_id
                && matches!(
                    generation.shares.get(&self.share),
                    Some(ShareSlot::Connecting(slot_tx)) if Arc::ptr_eq(slot_tx, &self.tx)
                )
            {
                generation.shares.remove(&self.share);
            }
        }
        let _ = self.tx.send(ConnectSignal::Cancelled);
    }
}

struct SharePool<B: SmbBackend> {
    backend: B,
    state: SyncMutex<PoolState<B::Handle>>,
}

impl<B: SmbBackend> SharePool<B> {
    fn new(backend: B) -> Self {
        let initial = Generation::new(0, backend.create_client());
        Self {
            backend,
            state: SyncMutex::new(PoolState::Open(initial)),
        }
    }

    async fn acquire_share(&self, share: &str) -> Result<ShareLease<B::Handle>, Error> {
        enum AcquireStep<C> {
            Cached(ShareLease<C>),
            Wait(watch::Receiver<ConnectSignal>),
            Connect {
                generation_id: u64,
                client: Arc<C>,
                tx: Arc<watch::Sender<ConnectSignal>>,
            },
            Closed,
        }

        loop {
            let step = {
                let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                match &mut *guard {
                    PoolState::Closed => AcquireStep::Closed,
                    PoolState::Open(generation) => match generation.shares.get(share) {
                        Some(ShareSlot::Connected) => AcquireStep::Cached(ShareLease {
                            generation_id: generation.id,
                            client: Arc::clone(&generation.client),
                            used_cached: true,
                        }),
                        Some(ShareSlot::Connecting(tx)) => AcquireStep::Wait(tx.subscribe()),
                        None => {
                            let (tx, _rx) = watch::channel(ConnectSignal::Pending);
                            let tx = Arc::new(tx);
                            generation
                                .shares
                                .insert(share.to_owned(), ShareSlot::Connecting(Arc::clone(&tx)));
                            AcquireStep::Connect {
                                generation_id: generation.id,
                                client: Arc::clone(&generation.client),
                                tx,
                            }
                        }
                    },
                }
            };

            match step {
                AcquireStep::Closed => return Err(closed_session_error()),
                AcquireStep::Cached(lease) => return Ok(lease),
                AcquireStep::Wait(mut rx) => {
                    let signal = rx
                        .wait_for(|state| !matches!(state, ConnectSignal::Pending))
                        .await
                        .map(|state| state.clone());
                    match signal {
                        Ok(
                            ConnectSignal::Connected
                            | ConnectSignal::Rotated
                            | ConnectSignal::Cancelled,
                        )
                        | Err(_) => continue,
                        Ok(ConnectSignal::Closed) => return Err(closed_session_error()),
                        Ok(ConnectSignal::Failed(message)) => {
                            return Err(Error::protocol(
                                "SMB share connection",
                                anyhow::anyhow!("{message}"),
                            ));
                        }
                        Ok(ConnectSignal::Pending) => continue,
                    }
                }
                AcquireStep::Connect {
                    generation_id,
                    client,
                    tx,
                } => {
                    let mut guard =
                        ConnectingGuard::new(&self.state, generation_id, share.to_owned(), tx);
                    let connected = self.backend.connect_share(&client, share).await;
                    guard.disarm();

                    match connected {
                        Ok(()) => {
                            let outcome = {
                                let mut state =
                                    self.state.lock().unwrap_or_else(PoisonError::into_inner);
                                match &mut *state {
                                    PoolState::Closed => ConnectSignal::Closed,
                                    PoolState::Open(generation)
                                        if generation.id == generation_id =>
                                    {
                                        generation
                                            .shares
                                            .insert(share.to_owned(), ShareSlot::Connected);
                                        ConnectSignal::Connected
                                    }
                                    PoolState::Open(_) => ConnectSignal::Rotated,
                                }
                            };
                            let _ = guard.tx.send(outcome.clone());
                            match outcome {
                                ConnectSignal::Connected => {
                                    return Ok(ShareLease {
                                        generation_id,
                                        client,
                                        used_cached: false,
                                    });
                                }
                                ConnectSignal::Closed => return Err(closed_session_error()),
                                ConnectSignal::Pending
                                | ConnectSignal::Failed(_)
                                | ConnectSignal::Rotated
                                | ConnectSignal::Cancelled => continue,
                            }
                        }
                        Err(error) => {
                            {
                                let mut state =
                                    self.state.lock().unwrap_or_else(PoisonError::into_inner);
                                if let PoolState::Open(generation) = &mut *state
                                    && generation.id == generation_id
                                    && matches!(
                                        generation.shares.get(share),
                                        Some(ShareSlot::Connecting(slot_tx))
                                            if Arc::ptr_eq(slot_tx, &guard.tx)
                                    )
                                {
                                    generation.shares.remove(share);
                                }
                            }
                            let _ = guard
                                .tx
                                .send(ConnectSignal::Failed(Arc::from(error.to_string())));
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    /// Replace `stale_generation_id` with a fresh backend client generation so `smb::Client`'s
    /// internal connection and tree caches are completely discarded. Concurrent callers observing
    /// the same stale generation coalesce onto the single replacement.
    async fn rotate_generation(&self, stale_generation_id: u64) {
        let (replaced_client, waiters) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &mut *state {
                PoolState::Open(generation) if generation.id == stale_generation_id => {
                    let next = Generation::new(
                        generation.id.wrapping_add(1),
                        self.backend.create_client(),
                    );
                    let old = std::mem::replace(generation, next);
                    let waiters: Vec<_> = old
                        .shares
                        .into_values()
                        .filter_map(|slot| match slot {
                            ShareSlot::Connecting(tx) => Some(tx),
                            ShareSlot::Connected => None,
                        })
                        .collect();
                    (Some(old.client), waiters)
                }
                PoolState::Open(_) | PoolState::Closed => (None, Vec::new()),
            }
        };
        for tx in waiters {
            let _ = tx.send(ConnectSignal::Rotated);
        }
        if let Some(old_client) = replaced_client {
            self.backend.close_stale_client(&old_client).await;
        }
    }

    async fn execute_with_retry<T, O, OFut>(
        &self,
        share: &str,
        policy: RetryPolicy,
        mut op: O,
    ) -> Result<T, Error>
    where
        O: FnMut(Arc<B::Handle>, u64) -> OFut,
        OFut: Future<Output = Result<T, ClassifiedError>>,
    {
        let lease = self.acquire_share(share).await?;
        match op(Arc::clone(&lease.client), lease.generation_id).await {
            Ok(value) => Ok(value),
            Err(first) => {
                if !first.kind.should_rotate() {
                    return Err(first.error);
                }
                self.rotate_generation(lease.generation_id).await;
                if !lease.used_cached || !first.kind.should_retry(policy) {
                    return Err(first.error);
                }
                let fresh = match self.acquire_share(share).await {
                    Ok(lease) => lease,
                    Err(reconnect_error) => {
                        return Err(Error::protocol(
                            "SMB reconnect after failure",
                            anyhow::anyhow!("{}; reconnect failed: {reconnect_error}", first.error),
                        ));
                    }
                };
                match op(Arc::clone(&fresh.client), fresh.generation_id).await {
                    Ok(value) => Ok(value),
                    Err(retry) => {
                        if retry.kind.should_rotate() {
                            self.rotate_generation(fresh.generation_id).await;
                        }
                        Err(Error::protocol(
                            "SMB retry after reconnect",
                            anyhow::anyhow!("{}; retry failed: {}", first.error, retry.error),
                        ))
                    }
                }
            }
        }
    }

    async fn close(&self) -> Result<(), Error> {
        let (client, waiters) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match std::mem::replace(&mut *state, PoolState::Closed) {
                PoolState::Open(generation) => {
                    let waiters: Vec<_> = generation
                        .shares
                        .into_values()
                        .filter_map(|slot| match slot {
                            ShareSlot::Connecting(tx) => Some(tx),
                            ShareSlot::Connected => None,
                        })
                        .collect();
                    (Some(generation.client), waiters)
                }
                PoolState::Closed => (None, Vec::new()),
            }
        };
        for tx in waiters {
            let _ = tx.send(ConnectSignal::Closed);
        }
        if let Some(client) = client {
            self.backend.close_client(&client).await?;
        }
        Ok(())
    }
}

pub(super) struct Client {
    pool: SharePool<LiveSmbBackend>,
    server: String,
}

impl Client {
    pub(super) async fn connect(
        address: &Address,
        credentials: Credentials,
    ) -> Result<Self, Error> {
        let server = if address.host().contains(':') {
            format!("[{}]:{}", address.host(), address.port())
        } else if address.port() == 445 {
            address.host().to_owned()
        } else {
            format!("{}:{}", address.host(), address.port())
        };
        let user = address.username();
        let backend = LiveSmbBackend {
            server: server.clone(),
            user,
            credentials,
        };
        let client = Self {
            pool: SharePool::new(backend),
            server,
        };
        if address.path() == "/" {
            client.pool.acquire_share("IPC$").await?;
        } else {
            let target = client.parse_unc(address)?;
            client.pool.acquire_share(&target.share).await?;
        }
        Ok(client)
    }

    fn parse_unc(&self, address: &Address) -> Result<ShareUnc, Error> {
        let path = address.path();
        let mut parts = path.trim_start_matches('/').splitn(2, '/');
        let share = parts
            .next()
            .filter(|v| !v.is_empty())
            .ok_or(Error::Unsupported("select an SMB share first"))?;
        let unc = UncPath::new(&self.server)
            .and_then(|v| v.with_share(share))
            .map_err(|e| Error::protocol("SMB path", e))?
            .with_path(parts.next().unwrap_or_default());
        Ok(ShareUnc {
            share: share.to_owned(),
            unc,
        })
    }

    async fn create_file_with_retry(
        &self,
        share: &str,
        unc: &UncPath,
        operation: &'static str,
        args: &FileCreateArgs,
        policy: RetryPolicy,
    ) -> Result<OpenedResource, Error> {
        self.pool
            .execute_with_retry(share, policy, |inner, generation_id| async move {
                inner
                    .create_file(unc, args)
                    .await
                    .map(|resource| OpenedResource {
                        resource,
                        generation_id,
                    })
                    .map_err(|error| ClassifiedError::protocol(operation, error))
            })
            .await
    }

    fn handle(resource: &Resource) -> &ResourceHandle {
        match resource {
            Resource::File(file) => file.handle(),
            Resource::Directory(dir) => dir.handle(),
            Resource::Pipe(pipe) => pipe.handle(),
        }
    }

    async fn finish<T>(resource: Resource, result: Result<T, ClassifiedError>) -> FinishOutcome<T> {
        let closed = Self::handle(&resource)
            .close()
            .await
            .map_err(|error| ClassifiedError::protocol("SMB close", error));
        match (result, closed) {
            (Ok(value), Ok(())) => FinishOutcome {
                result: Ok(value),
                should_rotate: false,
            },
            (Err(failure), Ok(())) | (Ok(_), Err(failure)) => FinishOutcome {
                result: Err(failure.error),
                should_rotate: failure.kind.should_rotate(),
            },
            (Err(op_failure), Err(close_failure)) => FinishOutcome {
                result: Err(Error::protocol(
                    "SMB operation and close",
                    anyhow::anyhow!("{}; {}", op_failure.error, close_failure.error),
                )),
                should_rotate: op_failure.kind.should_rotate()
                    || close_failure.kind.should_rotate(),
            },
        }
    }

    async fn finish_on_generation<T>(
        &self,
        generation_id: u64,
        resource: Resource,
        result: Result<T, ClassifiedError>,
    ) -> Result<T, Error> {
        let outcome = Self::finish(resource, result).await;
        if outcome.should_rotate {
            self.pool.rotate_generation(generation_id).await;
        }
        outcome.result
    }

    pub(super) async fn list(&self, address: &Address) -> Result<Vec<Entry>, Error> {
        if address.path() == "/" {
            let server = &self.server;
            let listed = self
                .pool
                .execute_with_retry("IPC$", RetryPolicy::Idempotent, |inner, _| async move {
                    inner.list_shares(server).await.map_err(|error| {
                        let kind = classify_smb_error(&error);
                        ClassifiedError::new(Error::ShareList(error.into()), kind)
                    })
                })
                .await?;
            return listed
                .into_iter()
                .filter_map(|v| v.netname.as_ref().map(|name| name.to_string()))
                .filter(|name| !name.ends_with('$'))
                .map(|name| {
                    Ok(Entry {
                        address: address.child(&name)?,
                        name,
                        kind: EntryKind::Directory,
                        size: None,
                        modified: None,
                    })
                })
                .collect();
        }
        let target = self.parse_unc(address)?;
        let args =
            FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB list open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let Resource::Directory(directory) = opened.resource else {
            return self
                .finish_on_generation(
                    opened.generation_id,
                    opened.resource,
                    Err(ClassifiedError::terminal(Error::Unsupported(
                        "location is not a directory",
                    ))),
                )
                .await;
        };
        let directory = Arc::new(directory);
        let result = async {
            let mut query = std::pin::pin!(
                Directory::query::<FileDirectoryInformation>(&directory, "*")
                    .await
                    .map_err(|error| ClassifiedError::protocol("SMB directory query", error))?
            );
            let mut entries = Vec::new();
            while let Some(item) = query.next().await {
                let item =
                    item.map_err(|error| ClassifiedError::protocol("SMB directory entry", error))?;
                let name = String::try_from(item.file_name).map_err(|error| {
                    ClassifiedError::terminal(Error::protocol("SMB filename", error))
                })?;
                if matches!(name.as_str(), "." | "..") {
                    continue;
                }
                let kind = Self::kind(item.file_attributes);
                let child_address = address.child(&name).map_err(ClassifiedError::terminal)?;
                entries.push(Entry {
                    address: child_address,
                    name,
                    kind,
                    size: (kind == EntryKind::File).then_some(item.end_of_file),
                    modified: (!item.last_write_time.is_zero())
                        .then(|| item.last_write_time.into()),
                });
            }
            Ok(entries)
        }
        .await;
        let directory = Arc::try_unwrap(directory)
            .map_err(|_| Error::Unsupported("SMB directory is still in use"))?;
        self.finish_on_generation(opened.generation_id, Resource::Directory(directory), result)
            .await
    }

    fn kind(attributes: FileAttributes) -> EntryKind {
        if attributes.reparse_point() {
            EntryKind::SymbolicLink
        } else if attributes.directory() {
            EntryKind::Directory
        } else {
            EntryKind::File
        }
    }

    fn stat_size(kind: EntryKind, end_of_file: u64) -> Option<u64> {
        (kind == EntryKind::File).then_some(end_of_file)
    }

    pub(super) async fn stat(&self, address: &Address) -> Result<Entry, Error> {
        let target = self.parse_unc(address)?;
        let mut args = FileCreateArgs::make_open_existing(
            FileAccessMask::new().with_file_read_attributes(true),
        );
        args.options = args.options.with_open_reparse_point(true);
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB metadata open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let result = async {
            let basic = Self::handle(&opened.resource)
                .query_info::<FileBasicInformation>()
                .await
                .map_err(|error| ClassifiedError::protocol("SMB metadata", error))?;
            let kind = Self::kind(basic.file_attributes);
            let size = if kind == EntryKind::File {
                let standard = Self::handle(&opened.resource)
                    .query_info::<FileStandardInformation>()
                    .await
                    .map_err(|error| ClassifiedError::protocol("SMB size", error))?;
                Self::stat_size(kind, standard.end_of_file)
            } else {
                None
            };
            Ok(Entry {
                address: address.clone(),
                name: address.name(),
                kind,
                size,
                modified: (!basic.last_write_time.is_zero()).then(|| basic.last_write_time.into()),
            })
        }
        .await;
        self.finish_on_generation(opened.generation_id, opened.resource, result)
            .await
    }

    pub(super) async fn mkdir(&self, address: &Address) -> Result<(), Error> {
        let target = self.parse_unc(address)?;
        let args = FileCreateArgs::make_create_new(
            FileAttributes::new().with_directory(true),
            CreateOptions::new().with_directory_file(true),
        );
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB mkdir",
                &args,
                RetryPolicy::NonIdempotentCreate,
            )
            .await?;
        self.finish_on_generation(opened.generation_id, opened.resource, Ok(()))
            .await
    }

    pub(super) async fn rename(&self, from: &Address, to: &Address) -> Result<(), Error> {
        let from_target = self.parse_unc(from)?;
        let to_target = self.parse_unc(to)?;
        if from_target.share != to_target.share {
            return Err(Error::Unsupported("rename across SMB shares"));
        }
        let mut args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true));
        args.options = args.options.with_open_reparse_point(true);
        let opened = self
            .create_file_with_retry(
                &from_target.share,
                &from_target.unc,
                "SMB rename open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let result = Self::handle(&opened.resource)
            .set_info(FileRenameInformation {
                replace_if_exists: false.into(),
                root_directory: 0,
                file_name: to_target.unc.path().unwrap_or_default().into(),
            })
            .await
            .map_err(|error| ClassifiedError::protocol("SMB rename", error));
        self.finish_on_generation(opened.generation_id, opened.resource, result)
            .await
    }

    fn remove_args(kind: EntryKind) -> FileCreateArgs {
        let mut args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true));
        let options = args.options.with_open_reparse_point(true);
        args.options = if kind == EntryKind::Directory {
            options.with_directory_file(true)
        } else {
            options.with_non_directory_file(true)
        };
        args
    }

    pub(super) async fn remove(&self, address: &Address, kind: EntryKind) -> Result<(), Error> {
        let target = self.parse_unc(address)?;
        let args = Self::remove_args(kind);
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB delete open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let result = Self::handle(&opened.resource)
            .set_info(FileDispositionInformation::default())
            .await
            .map_err(|error| ClassifiedError::protocol("SMB delete", error));
        self.finish_on_generation(opened.generation_id, opened.resource, result)
            .await
    }

    pub(super) async fn open(
        &self,
        address: &Address,
        create: bool,
    ) -> Result<super::Stream, Error> {
        let target = self.parse_unc(address)?;
        let (args, policy) = if create {
            (
                FileCreateArgs::make_create_new(
                    FileAttributes::new(),
                    CreateOptions::new().with_non_directory_file(true),
                ),
                RetryPolicy::NonIdempotentCreate,
            )
        } else {
            (
                FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true)),
                RetryPolicy::Idempotent,
            )
        };
        let opened = self
            .create_file_with_retry(&target.share, &target.unc, "SMB file open", &args, policy)
            .await?;
        match opened.resource {
            Resource::File(file) => Ok(super::Stream::smb(file)),
            other => {
                self.finish_on_generation(
                    opened.generation_id,
                    other,
                    Err(ClassifiedError::terminal(Error::Unsupported(
                        "not a regular file",
                    ))),
                )
                .await
            }
        }
    }

    pub(super) async fn close(&self) -> Result<(), Error> {
        self.pool.close().await
    }
}

#[cfg(test)]
mod tests;
