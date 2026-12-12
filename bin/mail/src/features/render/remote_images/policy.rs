//! RFC 9111 private HTTP cache policy for remote mail images.
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::Deserialize;

/// Maximum explicit freshness lifetime honored by the private image cache (1 year).
const MAX_FRESHNESS_SECS: i64 = 365 * 24 * 3600;
/// Maximum RFC 9111 §4.2.2 heuristic freshness lifetime derived from `Last-Modified` (24 hours).
const MAX_HEURISTIC_SECS: i64 = 24 * 3600;

#[derive(Clone, Debug, Default, Deserialize)]
pub(super) struct ResponseHeaders {
    #[serde(default)]
    pub cache_control: Option<String>,
    #[serde(default)]
    pub expires: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub age: Option<String>,
    #[serde(default)]
    pub pragma: Option<String>,
    #[serde(default)]
    pub vary: Option<String>,
    #[serde(default)]
    pub redirect_no_store: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CacheMeta {
    pub stored_at: i64,
    /// Unix epoch seconds until which the entry may be reused without revalidation (`0` = stale).
    pub fresh_until: i64,
    pub must_revalidate: bool,
    pub no_cache: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl CacheMeta {
    pub(super) fn is_fresh(&self, now: i64) -> bool {
        !self.no_cache && self.fresh_until > now
    }

    pub(super) fn has_validator(&self) -> bool {
        self.etag.is_some() || self.last_modified.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StoreDecision {
    /// Persist/cache the entry with the computed freshness & revalidation metadata.
    Store(CacheMeta),
    /// Do not cache this response, and evict any existing cached copy (e.g. `no-store`, `Vary: *`).
    EvictAndSkip,
    /// Response provided neither freshness lifetime nor validators; use once without persisting.
    UseOnce,
}

#[derive(Default)]
struct CacheControl {
    no_store: bool,
    no_cache: bool,
    must_revalidate: bool,
    max_age: Option<i64>,
}

fn parse_cache_control(raw: &str) -> CacheControl {
    let mut cc = CacheControl::default();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b','
        {
            i += 1;
        }
        let name = raw[name_start..i].trim();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
                let mut unescaped = String::new();
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        unescaped.push(bytes[i + 1] as char);
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        let ch = raw[i..].chars().next().unwrap_or('\0');
                        unescaped.push(ch);
                        i += ch.len_utf8();
                    }
                }
                value = Some(unescaped);
                while i < bytes.len() && bytes[i] != b',' {
                    i += 1;
                }
            } else {
                let val_start = i;
                while i < bytes.len() && bytes[i] != b',' {
                    i += 1;
                }
                value = Some(raw[val_start..i].trim().to_owned());
            }
        } else {
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
        }
        if name.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("no-store") {
            cc.no_store = true;
        } else if name.eq_ignore_ascii_case("no-cache") {
            cc.no_cache = true;
        } else if name.eq_ignore_ascii_case("must-revalidate") {
            cc.must_revalidate = true;
        } else if name.eq_ignore_ascii_case("max-age")
            && let Some(val) = value.as_deref()
            && !val.is_empty()
            && val.bytes().all(|b| b.is_ascii_digit())
        {
            let secs = val
                .parse::<u64>()
                .unwrap_or(MAX_FRESHNESS_SECS as u64)
                .min(MAX_FRESHNESS_SECS as u64) as i64;
            cc.max_age = Some(secs);
        }
    }
    cc
}

fn vary_forbids_caching(vary: Option<&str>) -> bool {
    vary.is_some_and(|raw| raw.split(',').any(|token| token.trim() == "*"))
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Parse an HTTP-date (RFC 9110 §5.6.7: IMF-fixdate / RFC 2822, RFC 850, or ANSI C `asctime()`).
pub(super) fn parse_http_date(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        return Some(dt.timestamp());
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%A, %d-%b-%y %H:%M:%S GMT") {
        return Some(naive.and_utc().timestamp());
    }
    let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, "%a %b %e %H:%M:%S %Y") {
        return Some(naive.and_utc().timestamp());
    }
    None
}

fn parse_age(raw: Option<&str>) -> i64 {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    if !val.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    val.parse::<u64>()
        .unwrap_or(MAX_FRESHNESS_SECS as u64)
        .min(MAX_FRESHNESS_SECS as u64) as i64
}

fn compute_meta(
    headers: &ResponseHeaders,
    request_time: i64,
    response_time: i64,
    prior: Option<&CacheMeta>,
) -> StoreDecision {
    let cc = headers
        .cache_control
        .as_deref()
        .map(parse_cache_control)
        .unwrap_or_default();

    if headers.redirect_no_store || cc.no_store || vary_forbids_caching(headers.vary.as_deref()) {
        return StoreDecision::EvictAndSkip;
    }

    let pragma_no_cache = headers.cache_control.is_none()
        && headers.pragma.as_deref().is_some_and(|p| {
            p.split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("no-cache"))
        });
    // RFC 9111 §3.2: a 304 response without Cache-Control/Pragma retains the stored response's
    // revalidation directives rather than clearing `no-cache` / `must-revalidate`.
    let inherit_directives =
        prior.is_some() && headers.cache_control.is_none() && headers.pragma.is_none();
    let no_cache = if inherit_directives {
        prior.is_some_and(|p| p.no_cache)
    } else {
        cc.no_cache || pragma_no_cache
    };
    let must_revalidate = if inherit_directives {
        prior.is_some_and(|p| p.must_revalidate)
    } else {
        cc.must_revalidate
    };

    let etag =
        non_empty_trimmed(headers.etag.as_deref()).or_else(|| prior.and_then(|p| p.etag.clone()));
    let last_modified = non_empty_trimmed(headers.last_modified.as_deref())
        .or_else(|| prior.and_then(|p| p.last_modified.clone()));

    let date_ts = headers
        .date
        .as_deref()
        .and_then(parse_http_date)
        .unwrap_or(response_time);

    // RFC 9111 §4.2.1 & §4.2.2 freshness lifetime priority:
    // 1. `Cache-Control: max-age` (private cache ignores `s-maxage`)
    // 2. `Expires` (invalid/past values mean already expired = 0)
    // 3. Heuristic freshness: 10% of `Date - Last-Modified`, capped at 24h
    let explicit_or_heuristic_lifetime: Option<i64> = if let Some(max_age) = cc.max_age {
        Some(max_age.clamp(0, MAX_FRESHNESS_SECS))
    } else if let Some(expires_raw) = headers.expires.as_deref() {
        let lifetime = parse_http_date(expires_raw)
            .map(|exp| exp.saturating_sub(date_ts).clamp(0, MAX_FRESHNESS_SECS))
            .unwrap_or(0);
        Some(lifetime)
    } else if let Some(lm_ts) = last_modified.as_deref().and_then(parse_http_date) {
        let age_since_mod = date_ts.saturating_sub(lm_ts).max(0);
        Some((age_since_mod / 10).clamp(0, MAX_HEURISTIC_SECS))
    } else {
        None
    };

    let has_validator = etag.is_some() || last_modified.is_some();

    // If `no-cache` was specified without any validator (`ETag` / `Last-Modified`), storing would
    // never enable a 304 hit, so skip storing.
    if no_cache && !has_validator {
        return StoreDecision::UseOnce;
    }

    let lifetime = match explicit_or_heuristic_lifetime {
        Some(secs) => secs,
        None if has_validator => 0,
        None => return StoreDecision::UseOnce,
    };

    // RFC 9111 §4.2.3 initial age calculation.
    let apparent_age = response_time.saturating_sub(date_ts).max(0);
    let response_delay = response_time.saturating_sub(request_time).max(0);
    let corrected_age = parse_age(headers.age.as_deref()).saturating_add(response_delay);
    let initial_age = apparent_age.max(corrected_age);

    let fresh_until = if no_cache || lifetime <= 0 {
        0
    } else {
        let remaining = lifetime.saturating_sub(initial_age);
        if remaining > 0 {
            response_time.saturating_add(remaining)
        } else {
            0
        }
    };

    // If the response is already expired/stale and carries no validator for future 304
    // revalidation, don't waste cache space storing an unusable entry.
    if fresh_until <= response_time && !has_validator {
        return StoreDecision::UseOnce;
    }

    StoreDecision::Store(CacheMeta {
        stored_at: response_time,
        fresh_until,
        must_revalidate,
        no_cache,
        etag,
        last_modified,
    })
}

/// Evaluate cacheability and freshness for a `200 OK` image response.
pub(super) fn evaluate_200(
    headers: &ResponseHeaders,
    request_time: i64,
    response_time: i64,
) -> StoreDecision {
    compute_meta(headers, request_time, response_time, None)
}

/// Merge refreshed headers from a `304 Not Modified` response onto an existing cached entry.
pub(super) fn merge_304(
    prior: &CacheMeta,
    headers: &ResponseHeaders,
    request_time: i64,
    response_time: i64,
) -> StoreDecision {
    compute_meta(headers, request_time, response_time, Some(prior))
}

pub(super) fn now_unix() -> i64 {
    Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_age_computes_freshness_minus_cdn_age_and_delay() {
        let headers = ResponseHeaders {
            cache_control: Some("public, max-age=3600, s-maxage=60".into()),
            age: Some("600".into()),
            etag: Some("\"v1\"".into()),
            ..Default::default()
        };
        let StoreDecision::Store(meta) = evaluate_200(&headers, 10_000, 10_002) else {
            panic!("expected Store");
        };
        // initial_age = max(0, 600 + 2) = 602 -> remaining = 2998 -> fresh_until = 13_000
        assert_eq!(meta.fresh_until, 13_000);
        assert!(meta.is_fresh(12_999));
        assert!(!meta.is_fresh(13_000));
        assert!(!meta.no_cache);
        assert_eq!(meta.etag.as_deref(), Some("\"v1\""));
    }

    #[test]
    fn no_store_and_vary_star_evict_and_never_store() {
        let no_store = ResponseHeaders {
            cache_control: Some("private, no-store, max-age=3600".into()),
            etag: Some("\"x\"".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_200(&no_store, 1000, 1000),
            StoreDecision::EvictAndSkip
        );

        let vary_star = ResponseHeaders {
            cache_control: Some("max-age=3600".into()),
            vary: Some("Accept-Encoding, *".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_200(&vary_star, 1000, 1000),
            StoreDecision::EvictAndSkip
        );

        let redirect_no_store = ResponseHeaders {
            cache_control: Some("max-age=3600".into()),
            redirect_no_store: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_200(&redirect_no_store, 1000, 1000),
            StoreDecision::EvictAndSkip
        );
    }

    #[test]
    fn no_cache_with_validator_stores_as_stale_for_304_revalidation() {
        let headers = ResponseHeaders {
            cache_control: Some("no-cache, must-revalidate".into()),
            etag: Some("\"abc\"".into()),
            ..Default::default()
        };
        let StoreDecision::Store(meta) = evaluate_200(&headers, 1000, 1000) else {
            panic!("expected Store for revalidation");
        };
        assert!(meta.no_cache);
        assert!(meta.must_revalidate);
        assert!(!meta.is_fresh(1000));
        assert!(meta.has_validator());

        // `no-cache` without ETag or Last-Modified has nothing to revalidate with -> UseOnce.
        let no_validator = ResponseHeaders {
            cache_control: Some("no-cache".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_200(&no_validator, 1000, 1000),
            StoreDecision::UseOnce
        );
    }

    #[test]
    fn expires_and_heuristic_last_modified_follow_rfc9111() {
        let expires = ResponseHeaders {
            date: Some("Sun, 06 Nov 1994 08:49:37 GMT".into()),
            expires: Some("Sun, 06 Nov 1994 09:49:37 GMT".into()),
            ..Default::default()
        };
        let date_ts = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT").unwrap();
        let StoreDecision::Store(meta) = evaluate_200(&expires, date_ts, date_ts) else {
            panic!("expected Store from Expires");
        };
        assert_eq!(meta.fresh_until, date_ts + 3600);

        // Invalid `Expires: 0` without validator -> expired -> UseOnce.
        let expired_zero = ResponseHeaders {
            expires: Some("0".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_200(&expired_zero, 5000, 5000),
            StoreDecision::UseOnce
        );

        // Heuristic 10% of age since Last-Modified (10 days -> 1 day = 86400s).
        let lm = ResponseHeaders {
            date: Some("Wed, 16 Nov 1994 08:49:37 GMT".into()),
            last_modified: Some("Sun, 06 Nov 1994 08:49:37 GMT".into()),
            ..Default::default()
        };
        let d2 = parse_http_date("Wed, 16 Nov 1994 08:49:37 GMT").unwrap();
        let StoreDecision::Store(hmeta) = evaluate_200(&lm, d2, d2) else {
            panic!("expected heuristic Store");
        };
        assert_eq!(hmeta.fresh_until, d2 + 86_400);
    }

    #[test]
    fn headerless_response_without_validators_is_not_persisted() {
        assert_eq!(
            evaluate_200(&ResponseHeaders::default(), 1000, 1000),
            StoreDecision::UseOnce
        );
    }

    #[test]
    fn merge_304_preserves_prior_validators_and_refreshes_freshness() {
        let prior = CacheMeta {
            stored_at: 1000,
            fresh_until: 0,
            must_revalidate: false,
            no_cache: true,
            etag: Some("\"v1\"".into()),
            last_modified: Some("Sun, 06 Nov 1994 08:49:37 GMT".into()),
        };
        let refresh = ResponseHeaders {
            cache_control: Some("max-age=600".into()),
            ..Default::default()
        };
        let StoreDecision::Store(updated) = merge_304(&prior, &refresh, 2000, 2000) else {
            panic!("expected updated Store");
        };
        assert_eq!(updated.fresh_until, 2600);
        assert!(!updated.no_cache);
        assert_eq!(updated.etag.as_deref(), Some("\"v1\""));
        assert_eq!(
            updated.last_modified.as_deref(),
            Some("Sun, 06 Nov 1994 08:49:37 GMT")
        );

        // Minimal 304 without Cache-Control retains prior no-cache and must-revalidate instead of
        // synthesizing heuristic freshness from Last-Modified.
        let strict_prior = CacheMeta {
            must_revalidate: true,
            ..prior
        };
        let minimal_304 = ResponseHeaders {
            date: Some("Wed, 16 Nov 1994 08:49:37 GMT".into()),
            ..Default::default()
        };
        let StoreDecision::Store(kept) = merge_304(&strict_prior, &minimal_304, 3000, 3000) else {
            panic!("expected retained Store");
        };
        assert!(kept.no_cache);
        assert!(kept.must_revalidate);
        assert!(!kept.is_fresh(3000));
    }

    #[test]
    fn parses_all_three_rfc9110_http_date_formats() {
        let expected = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT").unwrap();
        assert_eq!(
            parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT"),
            Some(expected)
        );
        assert_eq!(parse_http_date("Sun Nov  6 08:49:37 1994"), Some(expected));
    }
}
