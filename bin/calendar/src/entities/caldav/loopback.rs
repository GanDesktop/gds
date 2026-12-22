//! Built-in loopback CalDAV (RFC 4791 / RFC 6578 / RFC 6764) & `webcal://` demo server.
//!
//! Binds `127.0.0.1:0` and runs inside caller-supplied async execution (`scope.spawn(server.serve(rx))`
//! or `tokio::join!`) without invoking `tokio::spawn` directly.
mod handlers;

use super::super::ics::IcsDocument;
use super::super::model::{CalendarCollection, CalendarEvent, CalendarId, EventUid};
use super::super::todos::TodoItem;
use super::super::vdir::sanitize_uid_filename;
use super::http::{read_http_request, write_http_response};
use super::{CalDavError, sha256_hex};
use handlers::{default_webcal_feed, handle_request};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub(super) const DAV_ROOT: &str = "/dav/";
pub(super) const PRINCIPAL_HREF: &str = "/dav/principals/atlas/";
pub(super) const CALENDAR_HOME_HREF: &str = "/dav/calendars/atlas/";
pub(super) const WEBCAL_FEED_PATH: &str = "/feeds/releases.ics";

#[derive(Debug, Clone)]
pub(super) enum StoredEntry {
    Alive { ics: String, etag: String, rev: u64 },
    Deleted { rev: u64 },
}

#[derive(Debug, Clone)]
pub(super) struct ServerCollection {
    pub(super) meta: CalendarCollection,
    pub(super) rev: u64,
    /// Keyed by full resource href (`/dav/calendars/atlas/<slug>/<file>.ics`).
    pub(super) entries: BTreeMap<String, StoredEntry>,
}

impl ServerCollection {
    pub(super) fn sync_token(&self) -> String {
        format!("urn:gds:sync:{}:{}", self.meta.id, self.rev)
    }

    pub(super) fn ctag(&self) -> String {
        format!("ctag-{}-{}", self.meta.id, self.rev)
    }

    pub(super) fn parse_token(&self, raw: &str) -> Option<u64> {
        let prefix = format!("urn:gds:sync:{}:", self.meta.id);
        let rev = raw.strip_prefix(&prefix)?.parse::<u64>().ok()?;
        (rev <= self.rev).then_some(rev)
    }
}

#[derive(Debug)]
pub(super) struct ServerState {
    pub(super) collections: BTreeMap<String, ServerCollection>,
    pub(super) webcal_ics: String,
}

/// Clonable control handle for mutating remote state and reading bound URLs while the server runs.
#[derive(Debug, Clone)]
pub struct LoopbackCalDavHandle {
    addr: SocketAddr,
    state: Arc<Mutex<ServerState>>,
}

impl LoopbackCalDavHandle {
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    #[must_use]
    pub fn well_known_url(&self) -> String {
        format!("http://{}/.well-known/caldav", self.addr)
    }

    #[must_use]
    pub fn webcal_feed_url(&self) -> String {
        format!("webcal://{}{WEBCAL_FEED_PATH}", self.addr)
    }

    /// Replaces the `/feeds/releases.ics` `webcal://` document served by the loopback server.
    pub fn set_webcal_feed(&self, doc: &IcsDocument) {
        if let Ok(mut guard) = self.state.lock() {
            guard.webcal_ics = doc.to_ics();
        }
    }

    /// Simulates an external client creating or editing an event on the server, bumping `rev`
    /// and returning the new `ETag`.
    #[must_use]
    pub fn mutate_remote_event(&self, slug: &str, uid: &EventUid, ics: String) -> Option<String> {
        let mut guard = self.state.lock().ok()?;
        let col = guard.collections.get_mut(slug)?;
        col.rev = col.rev.saturating_add(1);
        let etag = compute_etag(&ics, col.rev);
        let href = format!(
            "{CALENDAR_HOME_HREF}{slug}/{}.ics",
            sanitize_uid_filename(uid)
        );
        col.entries.insert(
            href,
            StoredEntry::Alive {
                ics,
                etag: etag.clone(),
                rev: col.rev,
            },
        );
        Some(etag)
    }

    /// Simulates an external client deleting an event on the server (emitting an RFC 6578 tombstone).
    #[must_use]
    pub fn delete_remote_event(&self, slug: &str, uid: &EventUid) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        let Some(col) = guard.collections.get_mut(slug) else {
            return false;
        };
        let href = format!(
            "{CALENDAR_HOME_HREF}{slug}/{}.ics",
            sanitize_uid_filename(uid)
        );
        if matches!(col.entries.get(&href), Some(StoredEntry::Alive { .. })) {
            col.rev = col.rev.saturating_add(1);
            col.entries
                .insert(href, StoredEntry::Deleted { rev: col.rev });
            true
        } else {
            false
        }
    }

    /// Simulates an external client creating or editing a `VTODO` on the server, returning its `ETag`.
    #[must_use]
    pub fn mutate_remote_todo(&self, slug: &str, todo: &TodoItem) -> Option<String> {
        self.mutate_remote_event(slug, &todo.uid, todo.to_ics())
    }

    /// Simulates an external client deleting a `VTODO` on the server (RFC 6578 tombstone).
    #[must_use]
    pub fn delete_remote_todo(&self, slug: &str, uid: &EventUid) -> bool {
        self.delete_remote_event(slug, uid)
    }

    /// Mutates an existing remote event's summary and bumps its `sequence` & `ETag` so a
    /// concurrent local edit triggers a genuine RFC 4791 ETag `SyncConflict`.
    #[must_use]
    pub fn inject_conflict(
        &self,
        slug: &str,
        uid: &EventUid,
        remote_summary_suffix: &str,
    ) -> Option<String> {
        let mut guard = self.state.lock().ok()?;
        let col = guard.collections.get_mut(slug)?;
        let href = format!(
            "{CALENDAR_HOME_HREF}{slug}/{}.ics",
            sanitize_uid_filename(uid)
        );
        let StoredEntry::Alive { ics, .. } = col.entries.get(&href)? else {
            return None;
        };
        let cal_id = CalendarId::from_str(slug).ok()?;
        let mut doc = IcsDocument::parse(ics.as_bytes(), &cal_id).ok()?;
        let first = doc.events.first_mut()?;
        if !first.summary.ends_with(remote_summary_suffix) {
            first.summary.push_str(remote_summary_suffix);
        }
        first.sequence = first.sequence.saturating_add(1);
        first.last_modified = Some(chrono::Utc::now());
        let updated_ics = doc.to_ics();
        col.rev = col.rev.saturating_add(1);
        let new_etag = compute_etag(&updated_ics, col.rev);
        col.entries.insert(
            href,
            StoredEntry::Alive {
                ics: updated_ics,
                etag: new_etag.clone(),
                rev: col.rev,
            },
        );
        Some(new_etag)
    }
}

/// Self-contained RFC 4791 / RFC 6578 / RFC 6764 loopback server on `127.0.0.1:0`.
pub struct LoopbackCalDavServer {
    listener: TcpListener,
    handle: LoopbackCalDavHandle,
}

impl LoopbackCalDavServer {
    /// Binds `127.0.0.1:0` and seeds the server with `initial_collections` and `initial_events`.
    ///
    /// # Errors
    ///
    /// Fails if binding the loopback TCP socket fails.
    pub async fn bind(
        initial_collections: Vec<CalendarCollection>,
        initial_events: Vec<CalendarEvent>,
    ) -> Result<Self, CalDavError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;

        let mut collections: BTreeMap<String, ServerCollection> = BTreeMap::new();
        for col in initial_collections {
            let slug = col.id.as_str().to_owned();
            collections.insert(
                slug,
                ServerCollection {
                    meta: col,
                    rev: 1,
                    entries: BTreeMap::new(),
                },
            );
        }

        // Group events by (calendar_id, uid) so master + RECURRENCE-ID overrides share one resource.
        let mut grouped: BTreeMap<(String, EventUid), Vec<CalendarEvent>> = BTreeMap::new();
        for ev in initial_events {
            grouped
                .entry((ev.calendar_id.as_str().to_owned(), ev.uid.clone()))
                .or_default()
                .push(ev);
        }
        for ((slug, uid), events) in grouped {
            if let Some(col) = collections.get_mut(&slug) {
                let doc = IcsDocument::new(None, events);
                let ics = doc.to_ics();
                let etag = compute_etag(&ics, col.rev);
                let href = format!(
                    "{CALENDAR_HOME_HREF}{slug}/{}.ics",
                    sanitize_uid_filename(&uid)
                );
                col.entries.insert(
                    href,
                    StoredEntry::Alive {
                        ics,
                        etag,
                        rev: col.rev,
                    },
                );
            }
        }

        let state = Arc::new(Mutex::new(ServerState {
            collections,
            webcal_ics: default_webcal_feed().to_ics(),
        }));
        Ok(Self {
            listener,
            handle: LoopbackCalDavHandle { addr, state },
        })
    }

    #[must_use]
    pub fn handle(&self) -> LoopbackCalDavHandle {
        self.handle.clone()
    }

    /// Runs the accept loop until `shutdown` fires or is dropped.
    ///
    /// # Errors
    ///
    /// Fails on unrecoverable listener accept errors.
    pub async fn serve(self, mut shutdown: oneshot::Receiver<()>) -> Result<(), CalDavError> {
        loop {
            enum Event {
                Shutdown,
                Accepted(std::io::Result<(tokio::net::TcpStream, SocketAddr)>),
            }
            let event = tokio::select! {
                _ = &mut shutdown => Event::Shutdown,
                accepted = self.listener.accept() => Event::Accepted(accepted),
            };
            match event {
                Event::Shutdown => return Ok(()),
                Event::Accepted(Ok((mut stream, _))) => {
                    if let Ok(Some(req)) = read_http_request(&mut stream).await {
                        let (status, reason, headers, body) =
                            handle_request(&self.handle.state, &req);
                        let _ =
                            write_http_response(&mut stream, status, reason, &headers, &body).await;
                    }
                }
                Event::Accepted(Err(err)) => return Err(CalDavError::Io(err)),
            }
        }
    }

    /// Runs the accept loop over TLS using `acceptor`, ignoring individual handshake failures.
    ///
    /// # Errors
    ///
    /// Fails on unrecoverable listener accept errors.
    pub async fn serve_tls(
        self,
        acceptor: tokio_rustls::TlsAcceptor,
        mut shutdown: oneshot::Receiver<()>,
    ) -> Result<(), CalDavError> {
        loop {
            enum Event {
                Shutdown,
                Accepted(std::io::Result<(tokio::net::TcpStream, SocketAddr)>),
            }
            let event = tokio::select! {
                _ = &mut shutdown => Event::Shutdown,
                accepted = self.listener.accept() => Event::Accepted(accepted),
            };
            match event {
                Event::Shutdown => return Ok(()),
                Event::Accepted(Ok((stream, _))) => {
                    let Ok(mut tls_stream) = acceptor.accept(stream).await else {
                        continue;
                    };
                    if let Ok(Some(req)) = read_http_request(&mut tls_stream).await {
                        let (status, reason, headers, body) =
                            handle_request(&self.handle.state, &req);
                        let _ =
                            write_http_response(&mut tls_stream, status, reason, &headers, &body)
                                .await;
                    }
                }
                Event::Accepted(Err(err)) => return Err(CalDavError::Io(err)),
            }
        }
    }
}

pub(super) fn compute_etag(ics: &str, rev: u64) -> String {
    let digest = sha256_hex(format!("{rev}:{ics}").as_bytes());
    digest.chars().take(16).collect()
}
