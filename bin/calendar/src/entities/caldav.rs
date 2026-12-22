//! Pure-Rust CalDAV (RFC 4791), WebDAV Collection Sync (RFC 6578), Service Discovery (RFC 6764),
//! `webcal://`/`webcals://` feed subscription client, HTTPS/TLS transport, two-way `ETag` sync
//! engine (for both `VEVENT` and `VTODO`), and loopback demo server.
mod http;
pub mod loopback;
mod sync;
#[cfg(test)]
mod tests;
mod xml;

#[allow(unused_imports)]
pub use http::{
    HttpAuth, HttpMethod, HttpResponse, build_tls_client_config, default_tls_client_config,
    send_http_request,
};
#[allow(unused_imports)]
pub use loopback::{LoopbackCalDavHandle, LoopbackCalDavServer};
#[allow(unused_imports)]
pub use sync::{
    CalDavSyncEngine, CalDavSyncState, CollectionSyncState, ConflictResolution, SyncConflict,
    SyncReport, SyncedItemState, resource_ref,
};

use super::ics::{IcsDocument, IcsError};
use super::model::{CalendarCollection, CalendarId, Rgb};
use super::recurrence::DateWindow;
use super::store::StoreError;
use super::vdir::VdirError;
use http::{parse_http_url, send_request};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use xml::{
    mkcalendar_xml, normalize_etag, parse_multistatus, propfind_calendar_home_xml,
    propfind_collections_xml, propfind_principal_xml, report_calendar_multiget_xml,
    report_calendar_query_xml, report_sync_collection_xml, report_vtodo_query_xml,
};

#[derive(Debug, thiserror::Error)]
pub enum CalDavError {
    #[error("invalid CalDAV/webcal URL: {0}")]
    Url(String),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("network I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("HTTP protocol error: {0}")]
    Protocol(String),
    #[error("HTTP {status}: {detail}")]
    Http { status: u16, detail: String },
    #[error("invalid WebDAV/CalDAV XML: {0}")]
    Xml(String),
    #[error("ETag conflict on {href} (remote ETag: {remote_etag:?})")]
    Conflict {
        href: String,
        remote_etag: Option<String>,
    },
    #[error("remote sync-token expired; full resync required")]
    SyncTokenExpired,
    #[error(transparent)]
    Ics(#[from] IcsError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Vdir(#[from] VdirError),
    #[error("sync state I/O error at {path}: {detail}")]
    StateIo { path: PathBuf, detail: String },
}

/// Optional HTTP Basic credentials for a CalDAV server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalDavCredentials {
    pub username: String,
    pub password: String,
}

/// CalDAV server connection descriptor (`base_url` may point to `/` or `/.well-known/caldav`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalDavAccount {
    pub base_url: String,
    pub credentials: Option<CalDavCredentials>,
}

/// Metadata for one remote CalDAV calendar collection discovered via `PROPFIND`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCollection {
    pub href: String,
    pub slug: CalendarId,
    pub display_name: String,
    pub color: Option<Rgb>,
    pub description: String,
    pub ctag: Option<String>,
    pub sync_token: Option<String>,
    pub supported_components: Vec<String>,
}

impl RemoteCollection {
    /// Returns `true` if the collection supports `VTODO` items (or omits the property per RFC 4791 §5.2.3).
    #[must_use]
    pub fn supports_vtodo(&self) -> bool {
        self.supported_components.is_empty()
            || self
                .supported_components
                .iter()
                .any(|c| c.eq_ignore_ascii_case("VTODO"))
    }
}

/// Resource pointer & ETag returned by `sync-collection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteItemMeta {
    pub href: String,
    pub etag: String,
}

/// Full remote `.ics` resource fetched via `calendar-multiget` or `calendar-query`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEventResource {
    pub href: String,
    pub etag: String,
    pub ics_raw: String,
}

/// Incremental collection delta returned by RFC 6578 `REPORT sync-collection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncCollectionDelta {
    pub sync_token: Option<String>,
    pub changed: Vec<RemoteItemMeta>,
    pub deleted_hrefs: Vec<String>,
}

/// Stateless async RFC 4791 / RFC 6578 / RFC 6764 CalDAV & `webcal://`/`webcals://` client.
#[derive(Debug, Clone, Default)]
pub struct CalDavClient {
    tls_config: Option<Arc<rustls::ClientConfig>>,
}

impl CalDavClient {
    #[must_use]
    pub fn new() -> Self {
        Self { tls_config: None }
    }

    #[must_use]
    pub fn with_tls_config(tls_config: Arc<rustls::ClientConfig>) -> Self {
        Self {
            tls_config: Some(tls_config),
        }
    }

    #[must_use]
    pub fn tls_config(&self) -> Option<&Arc<rustls::ClientConfig>> {
        self.tls_config.as_ref()
    }

    /// RFC 6764 service discovery: resolves `/.well-known/caldav` (following redirects) ->
    /// `current-user-principal` -> `calendar-home-set` URL.
    ///
    /// # Errors
    ///
    /// Fails on network, HTTP, or XML errors, or when the server omits principal/home properties.
    pub async fn discover_calendar_home_from_well_known(
        &self,
        account: &CalDavAccount,
    ) -> Result<String, CalDavError> {
        let base = parse_http_url(&account.base_url)?;
        let well_known = base
            .join("/.well-known/caldav")
            .map_err(|e| CalDavError::Url(e.to_string()))?;
        let principal = self
            .discover_principal(account, well_known.as_str())
            .await?;
        self.discover_calendar_home(account, &principal).await
    }

    /// `PROPFIND` (`Depth: 0`) for `DAV:current-user-principal`.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP, XML, or missing principal href.
    pub async fn discover_principal(
        &self,
        account: &CalDavAccount,
        entry_url: &str,
    ) -> Result<String, CalDavError> {
        let resp = send_request(
            HttpMethod::Propfind,
            entry_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "0"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            propfind_principal_xml().as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        let href = ms
            .responses
            .into_iter()
            .find_map(|r| r.current_user_principal)
            .ok_or_else(|| CalDavError::Xml("missing DAV:current-user-principal".into()))?;
        resolve_href(&resp.final_url, &href)
    }

    /// `PROPFIND` (`Depth: 0`) for `CALDAV:calendar-home-set`.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP, XML, or missing calendar-home-set href.
    pub async fn discover_calendar_home(
        &self,
        account: &CalDavAccount,
        principal_url: &str,
    ) -> Result<String, CalDavError> {
        let resp = send_request(
            HttpMethod::Propfind,
            principal_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "0"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            propfind_calendar_home_xml().as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        let href = ms
            .responses
            .into_iter()
            .find_map(|r| r.calendar_home_set)
            .ok_or_else(|| CalDavError::Xml("missing CALDAV:calendar-home-set".into()))?;
        resolve_href(&resp.final_url, &href)
    }

    /// RFC 4791 §5.3.1 `MKCALENDAR`: creates a new remote calendar collection under `home_url`.
    ///
    /// # Errors
    ///
    /// Fails on transport, URL, or HTTP errors (e.g. `405` if the collection already exists).
    pub async fn mkcalendar(
        &self,
        account: &CalDavAccount,
        home_url: &str,
        collection: &CalendarCollection,
    ) -> Result<RemoteCollection, CalDavError> {
        let home = parse_http_url(home_url)?;
        let normalized_home = if home.path().ends_with('/') {
            home
        } else {
            parse_http_url(&format!("{home_url}/"))?
        };
        let target = normalized_home
            .join(&format!("{}/", collection.id.as_str()))
            .map_err(|e| CalDavError::Url(e.to_string()))?;
        let xml_body = mkcalendar_xml(
            &collection.display_name,
            collection.color.hex,
            &collection.description,
        );
        let resp = send_request(
            HttpMethod::Mkcalendar,
            target.as_str(),
            account.credentials.as_ref(),
            &[("Content-Type", "application/xml; charset=utf-8")],
            xml_body.as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        if resp.status != 201 && !(200..300).contains(&resp.status) {
            return Err(CalDavError::Http {
                status: resp.status,
                detail: String::from_utf8_lossy(&resp.body).into_owned(),
            });
        }
        Ok(RemoteCollection {
            href: target.path().to_owned(),
            slug: collection.id.clone(),
            display_name: collection.display_name.clone(),
            color: Some(collection.color.hex),
            description: collection.description.clone(),
            ctag: None,
            sync_token: None,
            supported_components: vec!["VEVENT".to_owned(), "VTODO".to_owned()],
        })
    }

    /// `PROPFIND` (`Depth: 1`) listing all calendar collections under `home_url`.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP, or XML errors.
    pub async fn list_collections(
        &self,
        account: &CalDavAccount,
        home_url: &str,
    ) -> Result<Vec<RemoteCollection>, CalDavError> {
        let resp = send_request(
            HttpMethod::Propfind,
            home_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            propfind_collections_xml().as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        let mut collections = Vec::new();
        for item in ms.responses {
            if !item.is_calendar {
                continue;
            }
            let slug_segment = item
                .href
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("calendar");
            let slug = CalendarId::from_str(slug_segment)
                .unwrap_or_else(|_| CalendarId::slugify(slug_segment));
            let display_name = item.display_name.unwrap_or_else(|| slug.to_string());
            let supported_components = if item.supported_components.is_empty() {
                vec!["VEVENT".to_owned(), "VTODO".to_owned()]
            } else {
                item.supported_components
            };
            collections.push(RemoteCollection {
                href: item.href,
                slug,
                display_name,
                color: item.color,
                description: item.description.unwrap_or_default(),
                ctag: item.ctag,
                sync_token: item.sync_token,
                supported_components,
            });
        }
        Ok(collections)
    }

    /// RFC 6578 `REPORT sync-collection`: fetches changed/deleted hrefs since `sync_token`.
    ///
    /// # Errors
    ///
    /// Returns [`CalDavError::SyncTokenExpired`] on HTTP `403` (`valid-sync-token`), or
    /// transport/XML errors.
    pub async fn sync_collection(
        &self,
        account: &CalDavAccount,
        collection_url: &str,
        sync_token: Option<&str>,
    ) -> Result<SyncCollectionDelta, CalDavError> {
        let xml_body = report_sync_collection_xml(sync_token);
        let resp = send_request(
            HttpMethod::Report,
            collection_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            xml_body.as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        if resp.status == 403 {
            return Err(CalDavError::SyncTokenExpired);
        }
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        let mut changed = Vec::new();
        let mut deleted_hrefs = Vec::new();
        for item in ms.responses {
            if item.status == Some(404) {
                deleted_hrefs.push(item.href);
            } else if let Some(etag) = item.etag {
                changed.push(RemoteItemMeta {
                    href: item.href,
                    etag,
                });
            }
        }
        Ok(SyncCollectionDelta {
            sync_token: ms.sync_token,
            changed,
            deleted_hrefs,
        })
    }

    /// RFC 4791 §7.9 `REPORT calendar-multiget` fetching full `.ics` payloads for `hrefs`.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP, or XML errors.
    pub async fn multiget(
        &self,
        account: &CalDavAccount,
        collection_url: &str,
        hrefs: &[String],
    ) -> Result<Vec<RemoteEventResource>, CalDavError> {
        if hrefs.is_empty() {
            return Ok(Vec::new());
        }
        let xml_body = report_calendar_multiget_xml(hrefs);
        let resp = send_request(
            HttpMethod::Report,
            collection_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            xml_body.as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        Ok(ms
            .responses
            .into_iter()
            .filter_map(|item| {
                Some(RemoteEventResource {
                    href: item.href,
                    etag: item.etag?,
                    ics_raw: item.calendar_data?,
                })
            })
            .collect())
    }

    /// RFC 4791 §7.8 `REPORT calendar-query` with an optional date-range filter.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP, or XML errors.
    pub async fn query_calendar(
        &self,
        account: &CalDavAccount,
        collection_url: &str,
        window: Option<DateWindow>,
    ) -> Result<Vec<RemoteEventResource>, CalDavError> {
        let xml_body = report_calendar_query_xml(window);
        let resp = send_request(
            HttpMethod::Report,
            collection_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            xml_body.as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        Ok(ms
            .responses
            .into_iter()
            .filter_map(|item| {
                Some(RemoteEventResource {
                    href: item.href,
                    etag: item.etag?,
                    ics_raw: item.calendar_data?,
                })
            })
            .collect())
    }

    /// RFC 4791 §7.8 `REPORT calendar-query` fetching all `VTODO` tasks in `collection_url`.
    ///
    /// # Errors
    ///
    /// Fails on transport, HTTP, or XML errors.
    pub async fn query_todos(
        &self,
        account: &CalDavAccount,
        collection_url: &str,
    ) -> Result<Vec<RemoteEventResource>, CalDavError> {
        let resp = send_request(
            HttpMethod::Report,
            collection_url,
            account.credentials.as_ref(),
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            report_vtodo_query_xml().as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        ensure_multistatus(&resp)?;
        let ms = parse_multistatus(resp.body_text()?)?;
        Ok(ms
            .responses
            .into_iter()
            .filter_map(|item| {
                Some(RemoteEventResource {
                    href: item.href,
                    etag: item.etag?,
                    ics_raw: item.calendar_data?,
                })
            })
            .collect())
    }

    /// RFC 4791 `PUT` with optimistic locking (`If-Match: "<etag>"` on update, `If-None-Match: *` on create).
    ///
    /// # Errors
    ///
    /// Returns [`CalDavError::Conflict`] on HTTP `412 Precondition Failed`.
    pub async fn put_event(
        &self,
        account: &CalDavAccount,
        resource_url: &str,
        ics: &str,
        if_match: Option<&str>,
    ) -> Result<String, CalDavError> {
        let quoted;
        let headers: Vec<(&str, &str)> = match if_match {
            Some(etag) => {
                quoted = format!("\"{}\"", normalize_etag(etag));
                vec![
                    ("Content-Type", "text/calendar; charset=utf-8"),
                    ("If-Match", quoted.as_str()),
                ]
            }
            None => vec![
                ("Content-Type", "text/calendar; charset=utf-8"),
                ("If-None-Match", "*"),
            ],
        };
        let resp = send_request(
            HttpMethod::Put,
            resource_url,
            account.credentials.as_ref(),
            &headers,
            ics.as_bytes(),
            self.tls_config.as_ref(),
        )
        .await?;
        if resp.status == 412 {
            return Err(CalDavError::Conflict {
                href: resource_url.to_owned(),
                remote_etag: resp.header("etag").map(normalize_etag),
            });
        }
        if !(200..300).contains(&resp.status) {
            return Err(CalDavError::Http {
                status: resp.status,
                detail: String::from_utf8_lossy(&resp.body).into_owned(),
            });
        }
        Ok(resp
            .header("etag")
            .map(normalize_etag)
            .unwrap_or_else(|| sha256_hex(ics.as_bytes())))
    }

    /// RFC 4791 `DELETE` with optional `If-Match` precondition (`404` succeeds idempotently).
    ///
    /// # Errors
    ///
    /// Returns [`CalDavError::Conflict`] on HTTP `412 Precondition Failed`.
    pub async fn delete_event(
        &self,
        account: &CalDavAccount,
        resource_url: &str,
        if_match: Option<&str>,
    ) -> Result<(), CalDavError> {
        let quoted;
        let headers: Vec<(&str, &str)> = match if_match {
            Some(etag) => {
                quoted = format!("\"{}\"", normalize_etag(etag));
                vec![("If-Match", quoted.as_str())]
            }
            None => Vec::new(),
        };
        let resp = send_request(
            HttpMethod::Delete,
            resource_url,
            account.credentials.as_ref(),
            &headers,
            &[],
            self.tls_config.as_ref(),
        )
        .await?;
        if resp.status == 412 {
            return Err(CalDavError::Conflict {
                href: resource_url.to_owned(),
                remote_etag: resp.header("etag").map(normalize_etag),
            });
        }
        if resp.status == 404 || (200..300).contains(&resp.status) {
            return Ok(());
        }
        Err(CalDavError::Http {
            status: resp.status,
            detail: String::from_utf8_lossy(&resp.body).into_owned(),
        })
    }

    /// Subscribes to a `webcal://` or `http://` `.ics` feed and parses it into an [`IcsDocument`].
    ///
    /// # Errors
    ///
    /// Fails on unsupported scheme, transport/HTTP errors, or malformed iCalendar output.
    pub async fn fetch_webcal_feed(
        &self,
        feed_url: &str,
        calendar_id: &CalendarId,
    ) -> Result<IcsDocument, CalDavError> {
        let resp = send_request(
            HttpMethod::Get,
            feed_url,
            None,
            &[],
            &[],
            self.tls_config.as_ref(),
        )
        .await?;
        if !(200..300).contains(&resp.status) {
            return Err(CalDavError::Http {
                status: resp.status,
                detail: String::from_utf8_lossy(&resp.body).into_owned(),
            });
        }
        Ok(IcsDocument::parse(&resp.body, calendar_id)?)
    }
}

fn ensure_multistatus(resp: &http::HttpResponse) -> Result<(), CalDavError> {
    if resp.status == 207 {
        return Ok(());
    }
    Err(CalDavError::Http {
        status: resp.status,
        detail: String::from_utf8_lossy(&resp.body).into_owned(),
    })
}

pub(super) fn resolve_href(base: &url::Url, href: &str) -> Result<String, CalDavError> {
    base.join(href)
        .map(String::from)
        .map_err(|e| CalDavError::Url(format!("failed to join href {href:?}: {e}")))
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
