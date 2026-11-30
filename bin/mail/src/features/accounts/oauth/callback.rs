use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub(super) fn nonce() -> Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) struct Callback {
    socket: TcpListener,
    pub redirect: Url,
    pub verifier: String,
    pub state: String,
}

impl Callback {
    pub fn bind(path: &str) -> Result<Self> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .or_else(|_| TcpListener::bind((Ipv6Addr::LOCALHOST, 0)))
            .context("Bind browser sign-in callback on loopback")?;
        let redirect = Url::parse(&format!("http://{}{path}", socket.local_addr()?))?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            redirect,
            verifier: nonce()?,
            state: nonce()?,
        })
    }
    pub fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }
    fn response(
        &self,
        stream: &TcpStream,
        issuer: &str,
        require_issuer: bool,
    ) -> Result<Option<Outcome>> {
        let mut socket = stream;
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut buffer = [0u8; 8192];
        let mut used = 0;
        let end = loop {
            if used == buffer.len() || Instant::now() >= deadline {
                return Ok(None);
            }
            let count = socket.read(&mut buffer[used..])?;
            if count == 0 {
                return Ok(None);
            }
            used += count;
            if let Some(index) = buffer[..used].windows(4).position(|p| p == b"\r\n\r\n") {
                break index;
            }
        };
        let mut lines = std::str::from_utf8(&buffer[..end])?.split("\r\n");
        let parts: Vec<_> = lines
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .collect();
        if parts.len() != 3 || parts[0] != "GET" || !matches!(parts[2], "HTTP/1.0" | "HTTP/1.1") {
            return Ok(None);
        }
        let Some((path, query)) = parts[1].split_once('?') else {
            return Ok(None);
        };
        if path != self.redirect.path() {
            return Ok(None);
        }
        let mut host = None;
        for line in lines {
            if let Some((key, value)) = line.split_once(':')
                && key.eq_ignore_ascii_case("host")
                && host.replace(value.trim()).is_some()
            {
                return Ok(None);
            }
        }
        let expected = self.socket.local_addr()?.to_string();
        if host != Some(expected.as_str()) {
            return Ok(None);
        }
        let mut pairs = std::collections::HashMap::new();
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if pairs.insert(key, value).is_some() {
                return Ok(None);
            }
        }
        if !pairs.get("state").is_some_and(|v| v.as_ref() == self.state)
            || (require_issuer && !pairs.contains_key("iss"))
            || pairs.get("iss").is_some_and(|v| v.as_ref() != issuer)
        {
            return Ok(None);
        }
        Ok(match (pairs.get("code"), pairs.get("error")) {
            (Some(code), None) if !code.is_empty() && code.len() <= 4096 => {
                Some(Outcome::Code(code.to_string()))
            }
            (None, Some(error)) => Some(Outcome::Denied(error.as_ref() == "access_denied")),
            _ => None,
        })
    }
    pub fn wait(&self, issuer: &str, require_issuer: bool, cancel: &AtomicBool) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(300);
        while Instant::now() < deadline {
            ensure!(!cancel.load(Ordering::Acquire), "Authorization cancelled");
            match self.socket.accept() {
                Ok((mut stream, _)) => {
                    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
                    let outcome = self
                        .response(&stream, issuer, require_issuer)
                        .unwrap_or(None);
                    let (status, body) = if outcome.is_some() {
                        ("200 OK", "You can close this tab and return to GDS Mail.")
                    } else {
                        ("400 Bad Request", "This sign-in callback was not accepted.")
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    match outcome {
                        Some(Outcome::Code(code)) => return Ok(code),
                        Some(Outcome::Denied(true)) => {
                            bail!("Authorization cancelled in the browser")
                        }
                        Some(Outcome::Denied(false)) => bail!("The provider denied authorization"),
                        None => {}
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(40))
                }
                Err(e) => return Err(e.into()),
            }
        }
        bail!("Browser sign-in timed out. Start again")
    }
}
enum Outcome {
    Code(String),
    Denied(bool),
}
