//! Minimal HTTP/1.1 over Tokio TCP for CalDAV, WebDAV, and `webcal://` endpoints.
use super::{CalDavCredentials, CalDavError};
use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HttpMethod {
    Get,
    Put,
    Delete,
    Propfind,
    Report,
    Mkcalendar,
    Options,
}

impl HttpMethod {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Propfind => "PROPFIND",
            Self::Report => "REPORT",
            Self::Mkcalendar => "MKCALENDAR",
            Self::Options => "OPTIONS",
        }
    }

    pub(super) fn parse(raw: &str) -> Option<Self> {
        Some(match raw.to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "PROPFIND" => Self::Propfind,
            "REPORT" => Self::Report,
            "MKCALENDAR" => Self::Mkcalendar,
            "OPTIONS" => Self::Options,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub final_url: Url,
}

impl HttpResponse {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(super) fn body_text(&self) -> Result<&str, CalDavError> {
        std::str::from_utf8(&self.body)
            .map_err(|e| CalDavError::Protocol(format!("non-UTF-8 HTTP response body: {e}")))
    }
}

#[derive(Debug, Clone)]
pub(super) struct IncomingRequest {
    pub method: HttpMethod,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl IncomingRequest {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Normalizes `webcal://` -> `http://` and parses into a [`Url`].
pub(super) fn parse_http_url(raw: &str) -> Result<Url, CalDavError> {
    let normalized = if let Some(rest) = raw.strip_prefix("webcal://") {
        format!("http://{rest}")
    } else if raw.starts_with("webcals://") || raw.starts_with("https://") {
        return Err(CalDavError::TlsNotSupported(raw.to_owned()));
    } else {
        raw.to_owned()
    };
    let url = Url::parse(&normalized).map_err(|e| CalDavError::Url(e.to_string()))?;
    if url.scheme() != "http" {
        return Err(CalDavError::Url(format!(
            "unsupported URL scheme {:?}",
            url.scheme()
        )));
    }
    Ok(url)
}

/// Executes an HTTP/1.1 request, following up to 5 `301`/`302`/`307`/`308` redirects.
pub(super) async fn send_request(
    method: HttpMethod,
    raw_url: &str,
    credentials: Option<&CalDavCredentials>,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Result<HttpResponse, CalDavError> {
    let mut current_url = parse_http_url(raw_url)?;
    for _ in 0..=MAX_REDIRECTS {
        let resp = send_once(method, &current_url, credentials, extra_headers, body).await?;
        if matches!(resp.status, 301 | 302 | 307 | 308)
            && let Some(location) = resp.header("location")
        {
            current_url = current_url
                .join(location.trim())
                .map_err(|e| CalDavError::Url(format!("invalid redirect {location:?}: {e}")))?;
            continue;
        }
        return Ok(resp);
    }
    Err(CalDavError::Protocol("too many HTTP redirects".into()))
}

async fn send_once(
    method: HttpMethod,
    url: &Url,
    credentials: Option<&CalDavCredentials>,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Result<HttpResponse, CalDavError> {
    let host = url
        .host_str()
        .ok_or_else(|| CalDavError::Url("URL is missing host".into()))?;
    let port = url.port_or_known_default().unwrap_or(80);
    let mut stream = TcpStream::connect((host, port)).await?;

    let mut path_and_query = url.path().to_owned();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(q) = url.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }

    let host_header = if let Some(p) = url.port() {
        format!("{host}:{p}")
    } else {
        host.to_owned()
    };

    let mut req = format!(
        "{} {} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: GDS-Calendar/0.1\r\nConnection: close\r\nContent-Length: {}\r\n",
        method.as_str(),
        path_and_query,
        body.len(),
    );
    if let Some(creds) = credentials {
        let raw_pair = format!("{}:{}", creds.username, creds.password);
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw_pair.as_bytes());
        req.push_str(&format!("Authorization: Basic {encoded}\r\n"));
    }
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");

    stream.write_all(req.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await?;

    let (head_bytes, mut tail) = read_http_head(&mut stream).await?;
    let head = std::str::from_utf8(&head_bytes)
        .map_err(|e| CalDavError::Protocol(format!("invalid HTTP response header UTF-8: {e}")))?;
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| CalDavError::Protocol("empty HTTP response".into()))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| CalDavError::Protocol(format!("malformed status line {status_line:?}")))?;

    let headers = parse_headers(lines);
    let body = read_http_body(
        &mut stream,
        &headers,
        &mut tail,
        status == 204 || status == 304,
    )
    .await?;
    Ok(HttpResponse {
        status,
        headers,
        body,
        final_url: url.clone(),
    })
}

/// Reads one HTTP/1.1 request from an accepted TCP stream (used by the loopback server).
pub(super) async fn read_http_request(
    stream: &mut TcpStream,
) -> Result<Option<IncomingRequest>, CalDavError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(pos) = find_crlf_crlf(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(CalDavError::Protocol("request headers too large".into()));
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(CalDavError::Protocol(
                "unexpected EOF reading request headers".into(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head = std::str::from_utf8(&buf[..head_end])
        .map_err(|e| CalDavError::Protocol(format!("invalid request header UTF-8: {e}")))?;
    let mut lines = head.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| CalDavError::Protocol("empty request line".into()))?;
    let mut parts = request_line.split_whitespace();
    let method_str = parts
        .next()
        .ok_or_else(|| CalDavError::Protocol("missing HTTP method".into()))?;
    let target = parts
        .next()
        .ok_or_else(|| CalDavError::Protocol("missing HTTP target".into()))?
        .to_owned();
    let method = HttpMethod::parse(method_str)
        .ok_or_else(|| CalDavError::Protocol(format!("unsupported method {method_str:?}")))?;

    let headers = parse_headers(lines);
    let mut tail = buf[head_end + 4..].to_vec();
    let body = read_http_body(stream, &headers, &mut tail, false).await?;
    Ok(Some(IncomingRequest {
        method,
        target,
        headers,
        body,
    }))
}

/// Writes one HTTP/1.1 response with `Connection: close` and `Content-Length`.
pub(super) async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Result<(), CalDavError> {
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    stream.write_all(out.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await?;
    Ok(())
}

async fn read_http_head(stream: &mut TcpStream) -> Result<(Vec<u8>, Vec<u8>), CalDavError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(pos) = find_crlf_crlf(&buf) {
            let tail = buf.split_off(pos + 4);
            buf.truncate(pos);
            return Ok((buf, tail));
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(CalDavError::Protocol("HTTP headers exceeded 64 KiB".into()));
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(CalDavError::Protocol(
                "EOF before end of HTTP headers".into(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

async fn read_http_body(
    stream: &mut TcpStream,
    headers: &[(String, String)],
    tail: &mut Vec<u8>,
    no_body_status: bool,
) -> Result<Vec<u8>, CalDavError> {
    if no_body_status {
        return Ok(Vec::new());
    }
    let is_chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
    });
    if is_chunked {
        return read_chunked_body(stream, tail).await;
    }
    if let Some(len) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
    {
        if len > MAX_BODY_BYTES {
            return Err(CalDavError::Protocol(format!(
                "HTTP body {len} exceeds limit"
            )));
        }
        let mut body = std::mem::take(tail);
        if body.len() > len {
            body.truncate(len);
        }
        while body.len() < len {
            let remaining = len - body.len();
            let mut chunk = vec![0u8; remaining.min(16_384)];
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(CalDavError::Protocol("truncated HTTP body".into()));
            }
            body.extend_from_slice(&chunk[..n]);
        }
        return Ok(body);
    }

    // No Content-Length and not chunked: read until EOF (for `Connection: close` responses).
    let mut body = std::mem::take(tail);
    let mut chunk = [0u8; 4096];
    loop {
        if body.len() > MAX_BODY_BYTES {
            return Err(CalDavError::Protocol(
                "HTTP body exceeded 8 MiB limit".into(),
            ));
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok(body)
}

async fn read_chunked_body(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> Result<Vec<u8>, CalDavError> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let crlf = loop {
            if let Some(pos) = find_crlf(buf) {
                break pos;
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(CalDavError::Protocol("truncated chunked header".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let size_line = std::str::from_utf8(&buf[..crlf])
            .map_err(|_| CalDavError::Protocol("invalid chunk size UTF-8".into()))?;
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| CalDavError::Protocol(format!("invalid chunk size {hex:?}")))?;
        buf.drain(..crlf + 2);
        if size == 0 {
            break;
        }
        if out.len().saturating_add(size) > MAX_BODY_BYTES {
            return Err(CalDavError::Protocol("chunked body exceeded limit".into()));
        }
        while buf.len() < size + 2 {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(CalDavError::Protocol("truncated chunked payload".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        out.extend_from_slice(&buf[..size]);
        buf.drain(..size + 2);
    }
    Ok(out)
}

fn parse_headers<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    headers
}

fn find_crlf_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}
