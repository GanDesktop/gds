//! Generation-tracked SMB share connection pool, error classification, and bounded retry logic.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex as SyncMutex, PoisonError},
    time::Duration,
};

use ::smb::{Client as SmbClient, ClientConfig, UncPath};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use super::super::super::{Credentials, Error};

const STALE_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RetryPolicy {
    /// Read-only or non-mutating handle opens safe to replay after any connection fault.
    Idempotent,
    /// Mutating `FILE_CREATE` requests (`mkdir`, `create_new`): only replay when the fault
    /// proves the request was rejected before creation, never on ambiguous mid-flight I/O.
    NonIdempotentCreate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SmbFailureKind {
    /// Domain, filesystem, authentication, or argument failure; keep the active generation.
    Terminal,
    /// Connection/session/tree fault proving the request did not execute on the server.
    RejectedBeforeExecution,
    /// Mid-flight transport/timeout fault where server execution outcome is uncertain.
    AmbiguousTransport,
}

impl SmbFailureKind {
    pub(super) fn should_rotate(self) -> bool {
        !matches!(self, Self::Terminal)
    }

    pub(super) fn should_retry(self, policy: RetryPolicy) -> bool {
        match self {
            Self::Terminal => false,
            Self::RejectedBeforeExecution => true,
            Self::AmbiguousTransport => matches!(policy, RetryPolicy::Idempotent),
        }
    }
}

pub(super) struct ClassifiedError {
    pub(super) error: Error,
    pub(super) kind: SmbFailureKind,
}

impl ClassifiedError {
    pub(super) fn new(error: Error, kind: SmbFailureKind) -> Self {
        Self { error, kind }
    }

    pub(super) fn terminal(error: Error) -> Self {
        Self {
            error,
            kind: SmbFailureKind::Terminal,
        }
    }

    pub(super) fn protocol(operation: &'static str, error: ::smb::Error) -> Self {
        let kind = classify_smb_error(&error);
        Self {
            error: map_smb_error(operation, error, false),
            kind,
        }
    }
}

fn is_smb_auth_status(status: u32, include_access_denied: bool) -> bool {
    use ::smb::Status;

    // Standard MS-ERREF authentication NTSTATUS codes not named in `smb-msg`'s `Status` enum.
    const STATUS_NO_SUCH_USER: u32 = 0xC000_0064;
    const STATUS_WRONG_PASSWORD: u32 = 0xC000_006A;
    const STATUS_ACCOUNT_RESTRICTION: u32 = 0xC000_006E;
    const STATUS_INVALID_LOGON_HOURS: u32 = 0xC000_006F;
    const STATUS_INVALID_WORKSTATION: u32 = 0xC000_0070;
    const STATUS_PASSWORD_EXPIRED: u32 = 0xC000_0071;
    const STATUS_ACCOUNT_DISABLED: u32 = 0xC000_0072;
    const STATUS_LOGON_TYPE_NOT_GRANTED: u32 = 0xC000_015B;
    const STATUS_ACCOUNT_EXPIRED: u32 = 0xC000_0193;
    const STATUS_PASSWORD_MUST_CHANGE: u32 = 0xC000_0224;

    match status {
        Status::U32_LOGON_FAILURE
        | Status::U32_USER_ACCOUNT_LOCKED_OUT
        | STATUS_NO_SUCH_USER
        | STATUS_WRONG_PASSWORD
        | STATUS_ACCOUNT_RESTRICTION
        | STATUS_INVALID_LOGON_HOURS
        | STATUS_INVALID_WORKSTATION
        | STATUS_PASSWORD_EXPIRED
        | STATUS_ACCOUNT_DISABLED
        | STATUS_LOGON_TYPE_NOT_GRANTED
        | STATUS_ACCOUNT_EXPIRED
        | STATUS_PASSWORD_MUST_CHANGE => true,
        Status::U32_ACCESS_DENIED => include_access_denied,
        _ => false,
    }
}

pub(super) fn map_smb_error(
    operation: &'static str,
    error: ::smb::Error,
    include_access_denied_as_auth: bool,
) -> Error {
    match &error {
        ::smb::Error::ReceivedErrorMessage(status, _)
        | ::smb::Error::UnexpectedMessageStatus(status)
            if is_smb_auth_status(*status, include_access_denied_as_auth) =>
        {
            Error::Authentication
        }
        _ => Error::protocol(operation, error),
    }
}

pub(super) fn classify_smb_error(error: &::smb::Error) -> SmbFailureKind {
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

pub(super) trait SmbBackend: Send + Sync + 'static {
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

pub(super) struct LiveSmbBackend {
    pub(super) server: String,
    pub(super) user: String,
    pub(super) credentials: Credentials,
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
                .map_err(|e| map_smb_error("SMB IPC connection", e, true))
        } else {
            let unc = UncPath::new(&self.server)
                .and_then(|v| v.with_share(share))
                .map_err(|e| Error::protocol("SMB path", e))?;
            client
                .share_connect(&unc, &self.user, self.credentials.password.clone())
                .await
                .map_err(|e| map_smb_error("SMB share connection", e, true))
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

struct Generation<C> {
    id: u64,
    client: Arc<C>,
    shares: HashMap<String, Arc<OnceCell<()>>>,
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

pub(super) struct ShareLease<C> {
    pub(super) generation_id: u64,
    pub(super) client: Arc<C>,
    pub(super) used_cached: bool,
}

fn closed_session_error() -> Error {
    Error::protocol("SMB session", anyhow::anyhow!("SMB session is closed"))
}

pub(super) struct SharePool<B: SmbBackend> {
    pub(super) backend: B,
    state: SyncMutex<PoolState<B::Handle>>,
}

impl<B: SmbBackend> SharePool<B> {
    pub(super) fn new(backend: B) -> Self {
        let initial = Generation::new(0, backend.create_client());
        Self {
            backend,
            state: SyncMutex::new(PoolState::Open(initial)),
        }
    }

    pub(super) async fn acquire_share(&self, share: &str) -> Result<ShareLease<B::Handle>, Error> {
        loop {
            let (generation_id, client, cell) = {
                let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                let PoolState::Open(generation) = &mut *guard else {
                    return Err(closed_session_error());
                };
                let cell = Arc::clone(
                    generation
                        .shares
                        .entry(share.to_owned())
                        .or_insert_with(|| Arc::new(OnceCell::new())),
                );
                if cell.initialized() {
                    return Ok(ShareLease {
                        generation_id: generation.id,
                        client: Arc::clone(&generation.client),
                        used_cached: true,
                    });
                }
                (generation.id, Arc::clone(&generation.client), cell)
            };

            let mut ran_connect = false;
            cell.get_or_try_init(|| async {
                ran_connect = true;
                self.backend.connect_share(&client, share).await
            })
            .await?;

            enum Outcome {
                Current,
                Rotated,
                Closed,
            }
            let outcome = {
                let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                match &*state {
                    PoolState::Closed => Outcome::Closed,
                    PoolState::Open(generation) if generation.id == generation_id => {
                        Outcome::Current
                    }
                    PoolState::Open(_) => Outcome::Rotated,
                }
            };
            match outcome {
                Outcome::Current => {
                    return Ok(ShareLease {
                        generation_id,
                        client,
                        used_cached: !ran_connect,
                    });
                }
                Outcome::Closed => {
                    if ran_connect {
                        self.backend.close_stale_client(&client).await;
                    }
                    return Err(closed_session_error());
                }
                Outcome::Rotated => {
                    if ran_connect {
                        self.backend.close_stale_client(&client).await;
                    }
                }
            }
        }
    }

    /// Replace `stale_generation_id` with a fresh backend client generation so `smb::Client`'s
    /// internal connection and tree caches are completely discarded. Concurrent callers observing
    /// the same stale generation coalesce onto the single replacement.
    pub(super) async fn rotate_generation(&self, stale_generation_id: u64) {
        let replaced_client = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &mut *state {
                PoolState::Open(generation) if generation.id == stale_generation_id => {
                    let next = Generation::new(
                        generation.id.wrapping_add(1),
                        self.backend.create_client(),
                    );
                    Some(std::mem::replace(generation, next).client)
                }
                PoolState::Open(_) | PoolState::Closed => None,
            }
        };
        if let Some(old_client) = replaced_client {
            self.backend.close_stale_client(&old_client).await;
        }
    }

    pub(super) async fn execute_with_retry<T, O, OFut>(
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
                    Err(Error::Authentication) => return Err(Error::Authentication),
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

    pub(super) async fn close(&self) -> Result<(), Error> {
        let client = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match std::mem::replace(&mut *state, PoolState::Closed) {
                PoolState::Open(generation) => Some(generation.client),
                PoolState::Closed => None,
            }
        };
        if let Some(client) = client {
            self.backend.close_client(&client).await?;
        }
        Ok(())
    }
}

pub(super) async fn acquire_initial_share<B: SmbBackend>(
    pool: &SharePool<B>,
    share: &str,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<(), Error> {
    let outcome = cancel
        .run_until_cancelled(tokio::time::timeout(timeout, pool.acquire_share(share)))
        .await;
    match outcome {
        Some(Ok(Ok(_))) => Ok(()),
        other => {
            let _ = tokio::time::timeout(STALE_CLOSE_TIMEOUT, pool.close()).await;
            match other {
                None => Err(Error::Cancelled),
                Some(Err(_)) => Err(Error::protocol(
                    "SMB connection timeout",
                    anyhow::anyhow!("SMB connection timed out after {}s", timeout.as_secs()),
                )),
                Some(Ok(Err(error))) => {
                    if cancel.is_cancelled() {
                        Err(Error::Cancelled)
                    } else {
                        Err(error)
                    }
                }
                Some(Ok(Ok(_))) => unreachable!(),
            }
        }
    }
}
