//! Scriptable Unix-domain socket JSON-RPC 2.0 IPC server, client, and wire DTOs.
//!
//! UI-free and `zgui`-free so both the headless daemon and GUI shell share one protocol.

mod dispatch;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use dispatch::{
    DataRpcContext, handle_data_rpc, occurrence_to_ipc_summary, reminder_to_ipc_summary,
};

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::accounts::AccountKind;

pub const JSONRPC_VERSION: &str = "2.0";
pub const MAX_IPC_FRAME_BYTES: usize = 256 * 1024;
pub const ERR_PARSE: i32 = -32700;
pub const ERR_INVALID_REQUEST: i32 = -32600;
pub const ERR_METHOD_NOT_FOUND: i32 = -32601;
pub const ERR_INVALID_PARAMS: i32 = -32602;
pub const ERR_INTERNAL: i32 = -32603;

#[cfg(unix)]
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns the default Unix-domain socket path (`$XDG_RUNTIME_DIR/gds-calendar.sock` when set).
#[must_use]
pub fn default_socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("gds-calendar.sock");
    }
    #[cfg(unix)]
    {
        std::env::temp_dir().join(format!("gds-calendar-{}.sock", nix::unistd::Uid::current()))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("gds-calendar.sock")
    }
}

/// JSON-RPC 2.0 request envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// JSON-RPC 2.0 response envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    #[must_use]
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: Some(result),
            error: None,
        }
    }

    #[must_use]
    pub fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

/// Compact event summary returned by `events.list` and `events.next`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcEventSummary {
    pub uid: String,
    pub calendar_id: String,
    pub summary: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub location: String,
    pub conference_url: Option<String>,
}

/// Compact reminder summary returned by `reminders.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcReminderSummary {
    pub notification_id: String,
    pub uid: String,
    pub summary: String,
    pub fire_at: String,
}

/// Compact account summary returned by `accounts.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcAccountSummary {
    pub id: String,
    pub display_name: String,
    pub kind: AccountKind,
    pub server_url: String,
    pub enabled: bool,
    pub read_only: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("calendar IPC socket is already active at {0}")]
    AlreadyRunning(PathBuf),
    #[error("no running calendar instance listening on {0}")]
    NotRunning(PathBuf),
    #[error("IPC protocol error: {0}")]
    Protocol(String),
    #[error("RPC error {code}: {message}", code = .0.code, message = .0.message)]
    Remote(RpcError),
    #[error("Unix-domain socket IPC is not supported on this platform")]
    UnsupportedPlatform,
}

/// One validated incoming JSON-RPC request paired with its reply channel.
pub struct IpcCall {
    pub request: RpcRequest,
    pub reply: tokio::sync::oneshot::Sender<RpcResponse>,
}

#[cfg(unix)]
pub struct IpcServer {
    listener: tokio::net::UnixListener,
    socket_path: PathBuf,
    tx: tokio::sync::mpsc::Sender<IpcCall>,
    cleanup_on_drop: bool,
}

#[cfg(unix)]
impl IpcServer {
    /// Binds a `0o600` Unix-domain socket at `socket_path`, removing stale files first.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::AlreadyRunning`] if another live instance accepts connections on
    /// `socket_path`, or [`IpcError::Io`] on filesystem/socket failures.
    pub async fn bind(
        socket_path: PathBuf,
    ) -> Result<(Self, tokio::sync::mpsc::Receiver<IpcCall>), IpcError> {
        use std::os::unix::fs::PermissionsExt as _;

        if let Some(parent) = socket_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        if std::fs::symlink_metadata(&socket_path).is_ok() {
            match tokio::net::UnixStream::connect(&socket_path).await {
                Ok(_) => return Err(IpcError::AlreadyRunning(socket_path)),
                Err(_) => match std::fs::remove_file(&socket_path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(IpcError::Io(err)),
                },
            }
        }

        let listener = tokio::net::UnixListener::bind(&socket_path)?;
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        Ok((
            Self {
                listener,
                socket_path,
                tx,
                cleanup_on_drop: true,
            },
            rx,
        ))
    }

    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Serves newline-delimited JSON-RPC 2.0 requests (one per connection) until `shutdown` fires
    /// or the receiver side of the call channel is dropped.
    pub async fn serve(self, mut shutdown: tokio::sync::oneshot::Receiver<()>) {
        loop {
            let stream = tokio::select! {
                _ = &mut shutdown => break,
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => stream,
                    Err(err) => {
                        tracing::debug!(%err, path = %self.socket_path.display(), "IPC accept failed");
                        continue;
                    }
                },
            };
            if !self.handle_connection(stream).await {
                break;
            }
        }
    }

    async fn handle_connection(&self, stream: tokio::net::UnixStream) -> bool {
        use tokio::io::BufReader;

        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        let read_result = tokio::time::timeout(
            IPC_IO_TIMEOUT,
            read_bounded_line(&mut reader, MAX_IPC_FRAME_BYTES),
        )
        .await;

        let response = match read_result {
            Err(_) => RpcResponse::err(
                Value::Null,
                ERR_INVALID_REQUEST,
                "IPC request read timed out",
            ),
            Ok(Err(err)) => {
                tracing::debug!(%err, "failed to read IPC request");
                return true;
            }
            Ok(Ok(LineRead::Eof)) => return true,
            Ok(Ok(LineRead::TooLong)) => RpcResponse::err(
                Value::Null,
                ERR_INVALID_REQUEST,
                "request frame exceeded limit",
            ),
            Ok(Ok(LineRead::Line(bytes))) => match self.dispatch_line(&bytes).await {
                DispatchOutcome::Respond(resp) => resp,
                DispatchOutcome::ChannelClosed => return false,
            },
        };

        let _ = write_json_line(&mut write_half, &response).await;
        true
    }

    async fn dispatch_line(&self, bytes: &[u8]) -> DispatchOutcome {
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) => {
                return DispatchOutcome::Respond(RpcResponse::err(
                    Value::Null,
                    ERR_PARSE,
                    format!("invalid UTF-8 in JSON-RPC request: {err}"),
                ));
            }
        };
        let request: RpcRequest = match serde_json::from_str(text) {
            Ok(req) => req,
            Err(err) => {
                return DispatchOutcome::Respond(RpcResponse::err(
                    Value::Null,
                    ERR_PARSE,
                    format!("malformed JSON-RPC request: {err}"),
                ));
            }
        };
        if request.jsonrpc != JSONRPC_VERSION || request.method.trim().is_empty() {
            return DispatchOutcome::Respond(RpcResponse::err(
                request.id,
                ERR_INVALID_REQUEST,
                "expected jsonrpc \"2.0\" and non-empty method",
            ));
        }
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        if self
            .tx
            .send(IpcCall {
                request,
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            return DispatchOutcome::ChannelClosed;
        }
        let response = reply_rx.await.unwrap_or_else(|_| {
            RpcResponse::err(Value::Null, ERR_INTERNAL, "IPC handler dropped request")
        });
        DispatchOutcome::Respond(response)
    }
}

#[cfg(unix)]
impl Drop for IpcServer {
    fn drop(&mut self) {
        if self.cleanup_on_drop {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }
}

#[cfg(unix)]
enum DispatchOutcome {
    Respond(RpcResponse),
    ChannelClosed,
}

#[cfg(unix)]
enum LineRead {
    Eof,
    TooLong,
    Line(Vec<u8>),
}

#[cfg(unix)]
async fn read_bounded_line<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut tokio::io::BufReader<R>,
    max_bytes: usize,
) -> std::io::Result<LineRead> {
    use tokio::io::AsyncBufReadExt as _;

    let mut buf = Vec::new();
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(LineRead::Eof);
            }
            trim_line_end(&mut buf);
            return Ok(LineRead::Line(buf));
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(pos) > max_bytes {
                reader.consume(pos + 1);
                return Ok(LineRead::TooLong);
            }
            buf.extend_from_slice(&chunk[..pos]);
            reader.consume(pos + 1);
            trim_line_end(&mut buf);
            return Ok(LineRead::Line(buf));
        }
        let chunk_len = chunk.len();
        if buf.len().saturating_add(chunk_len) > max_bytes {
            reader.consume(chunk_len);
            return Ok(LineRead::TooLong);
        }
        buf.extend_from_slice(chunk);
        reader.consume(chunk_len);
    }
}

#[cfg(unix)]
fn trim_line_end(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

#[cfg(unix)]
async fn write_json_line<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    value: &impl Serialize,
) -> Result<(), std::io::Error> {
    use tokio::io::AsyncWriteExt as _;

    let mut encoded = serde_json::to_vec(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    encoded.push(b'\n');
    writer.write_all(&encoded).await?;
    writer.flush().await
}

/// Sends one JSON-RPC 2.0 request to `socket_path` and returns its `result` payload.
///
/// # Errors
///
/// Returns [`IpcError::NotRunning`] when no listener exists at `socket_path`,
/// [`IpcError::Remote`] when the server returns a JSON-RPC error, or transport/protocol errors.
#[cfg(unix)]
pub async fn ipc_call(socket_path: &Path, method: &str, params: Value) -> Result<Value, IpcError> {
    use tokio::io::BufReader;

    let stream = tokio::net::UnixStream::connect(socket_path)
        .await
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                IpcError::NotRunning(socket_path.to_path_buf())
            }
            _ => IpcError::Io(err),
        })?;
    let (read_half, mut write_half) = stream.into_split();
    let request = RpcRequest {
        jsonrpc: JSONRPC_VERSION.to_owned(),
        id: serde_json::json!(1),
        method: method.to_owned(),
        params,
    };
    write_json_line(&mut write_half, &request).await?;

    let mut reader = BufReader::new(read_half);
    let line = tokio::time::timeout(
        IPC_IO_TIMEOUT,
        read_bounded_line(&mut reader, MAX_IPC_FRAME_BYTES),
    )
    .await
    .map_err(|_| IpcError::Protocol("IPC response timed out".to_owned()))??;
    let bytes = match line {
        LineRead::Eof => {
            return Err(IpcError::Protocol(
                "IPC server closed connection without replying".to_owned(),
            ));
        }
        LineRead::TooLong => {
            return Err(IpcError::Protocol(
                "IPC response frame exceeded limit".to_owned(),
            ));
        }
        LineRead::Line(bytes) => bytes,
    };
    let response: RpcResponse = serde_json::from_slice(&bytes)
        .map_err(|err| IpcError::Protocol(format!("invalid JSON-RPC response: {err}")))?;
    if response.jsonrpc != JSONRPC_VERSION {
        return Err(IpcError::Protocol(format!(
            "unexpected JSON-RPC version {:?}",
            response.jsonrpc
        )));
    }
    if let Some(error) = response.error {
        return Err(IpcError::Remote(error));
    }
    Ok(response.result.unwrap_or(Value::Null))
}

#[cfg(not(unix))]
pub struct IpcServer {
    socket_path: PathBuf,
}

#[cfg(not(unix))]
impl IpcServer {
    /// Returns [`IpcError::UnsupportedPlatform`] on non-Unix targets.
    ///
    /// # Errors
    ///
    /// Always returns [`IpcError::UnsupportedPlatform`].
    pub async fn bind(
        _socket_path: PathBuf,
    ) -> Result<(Self, tokio::sync::mpsc::Receiver<IpcCall>), IpcError> {
        Err(IpcError::UnsupportedPlatform)
    }

    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn serve(self, _shutdown: tokio::sync::oneshot::Receiver<()>) {}
}

#[cfg(not(unix))]
pub async fn ipc_call(
    _socket_path: &Path,
    _method: &str,
    _params: Value,
) -> Result<Value, IpcError> {
    Err(IpcError::UnsupportedPlatform)
}
